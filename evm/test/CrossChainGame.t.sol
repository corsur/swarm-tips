// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";
import {CertLib} from "../src/CertLib.sol";
import {PullPayment} from "../src/base/PullPayment.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// Trivial next-version implementation for the UUPS upgrade test.
contract CrossChainGameV2Probe is CrossChainGame {
    function versionTag() external pure returns (string memory) {
        return "v2";
    }
}

/// @notice Behavioral suite for the EVM leg: state machine, the panel's
///         eight flagged gaps (double-claim, inert cert, stale quote,
///         equivocation, refund-vs-skew timing, tranche clamp), and payoff
///         conservation (fuzzed). Pool accounting lives in the sibling
///         CrossChainGameInvariant.t.sol — this file declares no invariant_*
///         test, so claiming one here sent the reader looking for it.
contract CrossChainGameTest is Test {
    CrossChainGame internal game;
    CrossChainGame internal impl;

    bytes32 internal constant CHAIN_TAG = keccak256("eip155:84532");
    uint128 internal constant STAKE = 0.0025 ether;
    uint128 internal constant MAX_TRANCHE = 0.005 ether;
    // M6: generous so ordinary tests never trip the daily cap; the dedicated M6
    // test lowers it via setConfig to prove the rolling-24h cap enforces.
    uint128 internal constant DAILY_CAP = 100 ether;
    uint32 internal constant CLAIM_WINDOW = 3600;
    uint32 internal constant SKEW = 900;
    uint16 internal constant SPLIT_BPS = 5000;
    // Matchup reveal preimage with LSB == 1 (matches the checkpoints' matchupType
    // of 1); the cert's matchupCommitment is its sha256 so the terminal-checkpoint
    // binding (finding #5) holds. R_MATCHUP_HOMOG has LSB == 0 for homogeneous tests.
    bytes32 internal constant R_MATCHUP = bytes32(uint256(0xE1));
    bytes32 internal constant R_MATCHUP_HOMOG = bytes32(uint256(0xE0));

    address internal owner = makeAddr("owner");
    address internal treasury = makeAddr("treasury");
    address internal player = makeAddr("player");
    address internal lockOp = makeAddr("lockOperator");

    uint256 internal operatorPk = 0xA11CE;
    address internal operatorSigner;
    uint256 internal localSessionPk = 0xB0B;
    address internal localSession;
    uint256 internal counterSessionPk = 0xCa7;
    address internal counterSession;

    function setUp() public {
        // Realistic 2026 unix time so quote/deadline math never underflows
        // against Foundry's default block.timestamp of 1.
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        operatorSigner = vm.addr(operatorPk);
        localSession = vm.addr(localSessionPk);
        counterSession = vm.addr(counterSessionPk);

        impl = new CrossChainGame();
        game = _proxy(owner, operatorSigner, treasury);

        vm.deal(owner, 100 ether);
        vm.deal(player, 10 ether);
        vm.prank(owner);
        game.poolDeposit{value: 10 ether}();
    }

    // --- helpers ---------------------------------------------------------

    /// Deploy a proxy over the shared implementation with the given config.
    /// A SINGLE external create, so `vm.expectRevert` on a bad-config call sees
    /// only the reverting initializer (the impl is deployed once in setUp).
    function _proxy(address owner_, address operator_, address treasury_) internal returns (CrossChainGame) {
        bytes memory init = abi.encodeCall(
            CrossChainGame.initialize,
            (CHAIN_TAG, owner_, operator_, treasury_, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW)
        );
        return CrossChainGame(payable(address(new ERC1967Proxy(address(impl), init))));
    }

    function _fund(bytes32 matchId, bool playerIsP1) internal {
        uint64 fundDeadline = uint64(block.timestamp + 1 days);
        uint64 matchDeadline = uint64(block.timestamp + 2 days);
        vm.prank(player);
        game.createMatch{value: STAKE}(
            matchId,
            localSession,
            counterSession,
            playerIsP1,
            fundDeadline,
            matchDeadline,
            _createMatchSig(matchId, player, localSession, counterSession, playerIsP1, fundDeadline, matchDeadline)
        );
    }

    /// Operator authorization for createMatch (M4) — the digest the contract checks.
    function _createMatchSig(
        bytes32 matchId,
        address player_,
        address sessionKey,
        address counterSessionKey,
        bool playerIsP1,
        uint64 fundDeadline,
        uint64 matchDeadline
    ) internal view returns (bytes memory) {
        bytes32 digest = keccak256(
            abi.encode(
                block.chainid,
                address(game),
                matchId,
                player_,
                sessionKey,
                counterSessionKey,
                playerIsP1,
                fundDeadline,
                matchDeadline
            )
        );
        return _sign(operatorPk, digest);
    }

    function _playerIsP1(bytes32 matchId) internal view returns (bool p) {
        (,,,, p,,,,,,,,,,,,) = game.matches(matchId);
    }

    /// Permissionless lock: build a cert matching the funded match and the
    /// operator's match-live signature (the same sig relayed at pairing). No
    /// `owner` prank — anyone may submit + pay gas.
    function _lock(bytes32 matchId, uint128 tranche) internal {
        CertLib.MatchLiveCert memory cert = _cert(matchId, _playerIsP1(matchId), tranche);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    /// Build a match-live cert whose EVM leg (legB) matches the recorded
    /// escrow terms for `matchId`. Uses the default fund-time matchDeadline.
    function _cert(bytes32 matchId, bool playerIsP1, uint128 tranche)
        internal
        view
        returns (CertLib.MatchLiveCert memory cert)
    {
        return _certMd(matchId, playerIsP1, tranche, uint64(block.timestamp), uint64(block.timestamp + 2 days));
    }

    /// Same as `_cert` but with explicit `quoteTimestamp` + `matchDeadline`, so a
    /// lock built after a time-warp still matches a match funded earlier (the
    /// contract binds cert.matchDeadline == m.matchDeadline and checks quote
    /// freshness against the warped block time — and `vm.warp` does not update
    /// the test frame's own `block.timestamp` reads, so both must be passed in).
    function _certMd(bytes32 matchId, bool playerIsP1, uint128 tranche, uint64 quoteTimestamp, uint64 matchDeadline)
        internal
        view
        returns (CertLib.MatchLiveCert memory cert)
    {
        CertLib.Leg memory legA = CertLib.Leg({
            chainTag: keccak256("solana:devnet"),
            contractId: keccak256("solana-program"),
            player: keccak256("solana-player"),
            sessionKey: counterSession,
            stake: 0.05 ether,
            tranche: tranche
        });
        CertLib.Leg memory legB = CertLib.Leg({
            chainTag: CHAIN_TAG,
            contractId: bytes32(uint256(uint160(address(game)))),
            player: bytes32(uint256(uint160(player))),
            sessionKey: localSession,
            stake: STAKE,
            tranche: tranche
        });
        cert = CertLib.MatchLiveCert({
            matchId: matchId,
            tournamentId: 1,
            matchupCommitment: sha256(abi.encodePacked(R_MATCHUP)),
            legA: legA,
            legB: legB,
            quoteTimestamp: quoteTimestamp,
            quoteMaxAgeSecs: 300,
            matchDeadline: matchDeadline,
            claimWindowSecs: CLAIM_WINDOW,
            aIsP1: playerIsP1 ? 0 : 1
        });
    }

    /// Fund a match with explicit deadlines (default `_fund` derives them from
    /// fund-time, which a later warp would invalidate).
    function _fundWithDeadlines(bytes32 matchId, bool playerIsP1, uint64 fundDeadline, uint64 matchDeadline) internal {
        vm.prank(player);
        game.createMatch{value: STAKE}(
            matchId,
            localSession,
            counterSession,
            playerIsP1,
            fundDeadline,
            matchDeadline,
            _createMatchSig(matchId, player, localSession, counterSession, playerIsP1, fundDeadline, matchDeadline)
        );
    }

    function _sign(uint256 pk, bytes32 digest) internal view returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _liveSigs(CertLib.MatchLiveCert memory cert) internal view returns (bytes[3] memory) {
        bytes32 d = CertLib.matchLiveDigest(cert);
        return [_sign(counterSessionPk, d), _sign(localSessionPk, d), _sign(operatorPk, d)];
    }

    function _outcome(bytes32 matchId, bytes32 liveDigest, uint8 kind)
        internal
        pure
        returns (CertLib.OutcomeCert memory)
    {
        return CertLib.OutcomeCert({
            matchId: matchId,
            matchLiveDigest: liveDigest,
            outcomeKind: kind,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: keccak256("transcript")
        });
    }

    function _ocSigs(CertLib.OutcomeCert memory oc) internal view returns (bytes[3] memory) {
        bytes32 d = CertLib.outcomeDigest(oc);
        return [_sign(counterSessionPk, d), _sign(localSessionPk, d), _sign(operatorPk, d)];
    }

    function _settle(bytes32 matchId, bool playerIsP1, uint128 tranche, uint8 kind) internal {
        CertLib.MatchLiveCert memory cert = _cert(matchId, playerIsP1, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(matchId, liveDigest, kind);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    /// Read just the status (field 0) of a match without destructuring all
    /// 16 fields.
    function _status(bytes32 matchId) internal view returns (CrossChainGame.Status) {
        (CrossChainGame.Status status,,,,,,,,,,,,,,,,) = game.matches(matchId);
        return status;
    }

    /// The fixed global settlement-open boundary is anchored to
    /// matchDeadline + 8 * CLAIM_WINDOW (= fund time + 2 days + 8 * CLAIM_WINDOW),
    /// identical on both chains and never extended by local claim timestamps.
    function _warpPastClaimWindow() internal {
        vm.warp(block.timestamp + 2 days + 8 * CLAIM_WINDOW + 1);
    }

    // --- state machine ---------------------------------------------------

    function test_happyPath_winnerTakesStakePlusTranche() public {
        bytes32 id = keccak256("m1");
        uint128 tranche = STAKE; // counter-value of opponent stake
        _fund(id, true);
        _lock(id, tranche);

        uint256 before = player.balance;
        // Local player is P1 and wins the heterogeneous match.
        _settle(id, true, tranche, CertLib.HETERO_P1_WINS);

        // Pull-payment (M1): the win is credited, not pushed.
        assertEq(
            player.balance + game.withdrawable(player), before + STAKE + tranche, "winner credited stake + tranche"
        );
        assertEq(uint256(_status(id)), uint256(CrossChainGame.Status.Settled));
    }

    /// Push-preferred payout: a winning EOA is paid INSIDE the settle tx (matching
    /// the Solana xmatch leg, which pushes lamports at settle), so no separate
    /// withdraw is needed and the pull ledger is left empty. Brick-resistance for a
    /// reverting recipient is the fallback, proven in
    /// test_settleFallsBackToLedgerForRevertingWinner.
    function test_winnerIsPaidAtSettle_pushPreferred() public {
        bytes32 id = keccak256("m1-withdraw");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        uint256 before = player.balance;
        _settle(id, true, tranche, CertLib.HETERO_P1_WINS);

        assertEq(player.balance, before + STAKE + tranche, "winner paid at settle, no withdraw needed");
        assertEq(game.withdrawable(player), 0, "nothing left in the pull ledger");

        vm.prank(player);
        vm.expectRevert(PullPayment.NothingToWithdraw.selector);
        game.withdraw();
    }

    /// M4: createMatch requires an operator signature over the exact creation
    /// (matchId bound to msg.sender + session keys + seat + deadlines), so a
    /// griefer can't squat a paired matchId before the assigned player funds.
    function test_M4_matchIdSquatRequiresOperatorSig() public {
        bytes32 id = keccak256("m4-squat");
        address squatter = makeAddr("squatter");
        vm.deal(squatter, 10 ether);
        uint64 fd = uint64(block.timestamp + 1 days);
        uint64 md = uint64(block.timestamp + 2 days);

        // (a) No valid operator authorization → reverts.
        bytes memory badSig = _sign(0xBEEF, keccak256("not the digest"));
        vm.prank(squatter);
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, badSig);

        // (b) A sig the operator signed for the LEGIT player can't be replayed by
        // the squatter — msg.sender is bound into the digest.
        bytes memory legitSig = _createMatchSig(id, player, localSession, counterSession, true, fd, md);
        vm.prank(squatter);
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, legitSig);

        // (c) The assigned player (matching the signed digest) creates the match.
        _fund(id, true);
        assertEq(uint256(_status(id)), uint256(CrossChainGame.Status.Funded), "authorized create succeeds");
    }

    /// L1: setConfig rejects out-of-range stake / tranche / windows.
    function test_L1_setConfigRejectsOutOfRangeValues() public {
        vm.startPrank(owner);
        // stake below the dust floor
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, 1, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);
        // maxTranche over 10x stake
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, STAKE * 11, DAILY_CAP, CLAIM_WINDOW, SKEW);
        // claim window below the 60s floor
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 59, SKEW);
        // skew over the 30-day cap
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, 31 days);
        vm.stopPrank();
    }

    function test_loserForfeit_reimbursesFullStakeToPool() public {
        bytes32 id = keccak256("m2");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        uint256 poolBefore = game.poolFree();
        uint256 treBefore = treasury.balance + game.withdrawable(treasury);
        // Local P1 loses → P2 wins; 100% of local stake reimburses the operator pool (P1-01).
        _settle(id, true, tranche, CertLib.HETERO_P2_WINS);

        assertEq(treasury.balance + game.withdrawable(treasury), treBefore, "no treasury skim on LoseAll");
        assertEq(game.poolFree(), poolBefore + tranche + STAKE, "tranche released + 100% stake reimbursement");
    }

    function test_P1_01_winAllPlusLoseAll_zeroNetFloatDrift() public {
        // Simulates both legs of an equal-value cross-chain winner-takes-all match:
        // Leg A (winner) consumes `tranche == STAKE` from pool; Leg B (loser) reimburses
        // 100% of `STAKE` back to pool -> 0-net float drift across both chains.
        uint256 poolStart = game.poolFree();
        uint128 tranche = STAKE;

        bytes32 winLeg = keccak256("solvency-win-leg");
        _fund(winLeg, true);
        _lock(winLeg, tranche);
        _settle(winLeg, true, tranche, CertLib.HETERO_P1_WINS);

        bytes32 loseLeg = keccak256("solvency-lose-leg");
        _fund(loseLeg, false);
        _lock(loseLeg, tranche);
        _settle(loseLeg, false, tranche, CertLib.HETERO_P1_WINS);

        assertEq(game.poolFree(), poolStart, "WinAll + LoseAll produces 0-net float drift");
        assertEq(game.poolLocked(), 0, "no locked tranches remain");
        assertEq(game.withdrawable(treasury), 0, "no treasury skim on winner-takes-all");
    }

    // --- panel gap: double-claim is structurally impossible --------------

    function test_doubleSettle_sameCert_reverts() public {
        bytes32 id = keccak256("m3");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);
        _settle(id, true, tranche, CertLib.HETERO_P1_WINS);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    // --- panel gap: cert without a lock is inert -------------------------

    function test_settle_withoutLock_reverts() public {
        bytes32 id = keccak256("m4");
        _fund(id, true); // funded, never locked
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    // --- panel gap: cert-term mismatch rejected --------------------------

    function test_settle_wrongStakeInCert_reverts() public {
        bytes32 id = keccak256("m5");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        cert.legB.stake = STAKE + 1; // tampered
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.CertMismatch.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    function test_settle_wrongChainTag_reverts() public {
        bytes32 id = keccak256("m5b");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        cert.legB.chainTag = keccak256("eip155:1"); // different chain
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.CertMismatch.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    // --- panel gap: stale quote rejected ---------------------------------

    function test_settle_staleQuote_reverts() public {
        bytes32 id = keccak256("m6");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        // Quote far enough in the past that quote + maxAge < lockedAt.
        cert.quoteTimestamp = uint64(block.timestamp - 1000);
        cert.quoteMaxAgeSecs = 300;
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.StaleQuote.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));
    }

    // --- panel gap: bad signature rejected -------------------------------

    function test_settle_forgedOperatorSig_reverts() public {
        bytes32 id = keccak256("m7");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        bytes[3] memory sigs =
            [_sign(counterSessionPk, liveDigest), _sign(localSessionPk, liveDigest), _sign(0xDEAD, liveDigest)];
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.settle(cert, oc, sigs, _ocSigs(oc));
    }

    // --- panel gap: tranche clamp ----------------------------------------

    function test_lockTranche_overMax_reverts() public {
        bytes32 id = keccak256("m8");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, MAX_TRANCHE + 1);
        vm.expectRevert(CrossChainGame.TrancheTooLarge.selector);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    function test_lockTranche_overPool_reverts() public {
        // Drain pool to below the tranche. Read poolFree BEFORE the prank
        // so the prank lands on poolWithdraw, not the view call.
        uint256 free = game.poolFree();
        vm.prank(owner);
        game.poolWithdraw(free);
        bytes32 id = keccak256("m8b");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        vm.expectRevert(CrossChainGame.PoolInsufficient.selector);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    // --- M6: rolling-24h aggregate tranche-lock cap ------------------------

    function test_M6_setConfigRejectsCapBelowMaxTranche() public {
        // The daily cap must admit at least one max-tranche match.
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, MAX_TRANCHE - 1, CLAIM_WINDOW, SKEW);
    }

    function test_M6_dailyTrancheCap_blocksExcessLocksInWindow() public {
        // Lower the cap to exactly one max tranche: the first lock fills the
        // day, the second (same window) is rejected — bounding a compromised
        // operator to dailyTrancheCapWei per day.
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, MAX_TRANCHE, CLAIM_WINDOW, SKEW);

        bytes32 id1 = keccak256("m6a");
        bytes32 id2 = keccak256("m6b");
        _fund(id1, true);
        _fund(id2, true);

        _lock(id1, MAX_TRANCHE); // fills the daily cap
        assertEq(uint256(game.trancheLockedInWindow()), MAX_TRANCHE);

        CertLib.MatchLiveCert memory cert = _cert(id2, true, MAX_TRANCHE);
        vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    function test_M6_dailyTrancheCap_resetsAfterWindow() public {
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, MAX_TRANCHE, CLAIM_WINDOW, SKEW);

        // Fund BOTH matches now with far-future deadlines so they survive a warp
        // past the 24h tranche window (the lock cert binds matchDeadline, so it
        // must equal the fund-time value).
        uint64 t0 = uint64(block.timestamp);
        uint64 md = t0 + 5 days;
        uint64 fd = t0 + 4 days;
        bytes32 id1 = keccak256("m6c");
        bytes32 id2 = keccak256("m6d");
        _fundWithDeadlines(id1, true, fd, md);
        _fundWithDeadlines(id2, true, fd, md);

        // Lock id1 → fills the daily cap for this window.
        CertLib.MatchLiveCert memory c1 = _certMd(id1, true, MAX_TRANCHE, t0, md);
        game.lockTranche(c1, _sign(operatorPk, CertLib.matchLiveDigest(c1)));
        assertEq(uint256(game.trancheLockedInWindow()), MAX_TRANCHE);

        // Roll past the 24h window (still well before the 5-day match deadline):
        // the next lock resets the running total and succeeds. Pass the warped
        // time explicitly as the quote timestamp (vm.warp doesn't update the test
        // frame's own block.timestamp reads).
        uint64 warped = t0 + 1 days + 1;
        vm.warp(warped);
        CertLib.MatchLiveCert memory c2 = _certMd(id2, true, MAX_TRANCHE, warped, md);
        game.lockTranche(c2, _sign(operatorPk, CertLib.matchLiveDigest(c2)));

        assertEq(uint256(game.trancheLockedInWindow()), MAX_TRANCHE, "window reset to a single tranche");
        assertEq(uint256(_status(id2)), uint256(CrossChainGame.Status.Locked));
    }

    // --- permissionless lock: operator-sig authorizes, caller pays gas -----

    function test_lockTranche_permissionless_anyCallerCanLock() public {
        bytes32 id = keccak256("m8c");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes memory sig = _sign(operatorPk, CertLib.matchLiveDigest(cert));
        // A random non-owner submits the lock and pays gas — the whole point.
        vm.prank(makeAddr("randomCranker"));
        game.lockTranche(cert, sig);
        assertEq(uint256(_status(id)), uint256(CrossChainGame.Status.Locked));
    }

    function test_lockTranche_badOperatorSig_reverts() public {
        bytes32 id = keccak256("m8d");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        // Signed by a session key, not the operator → BadSignature.
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.lockTranche(cert, _sign(localSessionPk, CertLib.matchLiveDigest(cert)));
    }

    function test_lockTranche_staleQuote_reverts() public {
        bytes32 id = keccak256("m8e");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        // Warp past quoteMaxAgeSecs (300) so the freshness check fails at lock.
        vm.warp(block.timestamp + 301);
        vm.expectRevert(CrossChainGame.StaleQuote.selector);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    function test_lockTranche_tamperedTranche_reverts() public {
        // Operator signs tranche=STAKE; a caller submits a cert with a larger
        // tranche. The digest changes, so the operator sig no longer recovers.
        bytes32 id = keccak256("m8f");
        _fund(id, true);
        CertLib.MatchLiveCert memory signed = _cert(id, true, STAKE);
        bytes memory sig = _sign(operatorPk, CertLib.matchLiveDigest(signed));
        CertLib.MatchLiveCert memory tampered = _cert(id, true, MAX_TRANCHE);
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.lockTranche(tampered, sig);
    }

    // --- panel gap: refund timing vs skew --------------------------------

    function test_refundNoCert_onlyAfterFundDeadline() public {
        bytes32 id = keccak256("m9");
        _fund(id, true);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundNoCert(id);

        // CRIT-2: still reverts through fundDeadline + 2 * SKEW.
        vm.warp(block.timestamp + 1 days + 2 * SKEW);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundNoCert(id);

        vm.warp(block.timestamp + 1);
        uint256 before = player.balance;
        game.refundNoCert(id);
        assertEq(player.balance + game.withdrawable(player), before + STAKE);
    }

    function test_refundTimeout_releasesTrancheAfterSkew() public {
        bytes32 id = keccak256("m10");
        _fund(id, true);
        _lock(id, STAKE);
        uint256 lockedBefore = game.poolLocked();
        assertEq(lockedBefore, STAKE);

        // Too early: matchDeadline + 8*claimWindow + 2*skew not yet reached (SF1 / F-01).
        vm.warp(block.timestamp + 2 days + 8 * CLAIM_WINDOW + SKEW);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundTimeout(id);

        vm.warp(block.timestamp + 2 * SKEW);
        uint256 before = player.balance;
        game.refundTimeout(id);
        assertEq(player.balance + game.withdrawable(player), before + STAKE, "stake refunded");
        assertEq(game.poolLocked(), 0, "tranche released");
    }

    // --- claim path ------------------------------------------------------

    function _checkpoint(bytes32 liveDigest, uint8 stepCount, uint8 p1Guess, uint8 p2Guess, uint8 firstCommitter)
        internal
        pure
        returns (CertLib.Checkpoint memory)
    {
        return CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: stepCount,
            p1Commit: keccak256("p1c"),
            p2Commit: keccak256("p2c"),
            p1Guess: p1Guess,
            p2Guess: p2Guess,
            firstCommitter: firstCommitter,
            matchupType: 1,
            transcriptHash: keccak256("t"),
            rMatchup: R_MATCHUP
        });
    }

    function _cpSigs(CertLib.Checkpoint memory cp) internal view returns (bytes[2] memory) {
        bytes32 d = CertLib.checkpointDigest(cp);
        return [_sign(counterSessionPk, d), _sign(localSessionPk, d)];
    }

    /// M2: the claim window is snapshotted at lock, so an owner setConfig that
    /// lowers maxClaimWindowSecs below the locked cert's claimWindowSecs cannot
    /// DoS a valid openClaim (which previously re-validated against live config).
    function test_M2_setConfigCannotDosOpenClaim() public {
        bytes32 id = keccak256("m2-dos");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        // Shrink maxClaimWindowSecs to the valid floor above 2*SKEW (1801), still
        // far below the locked cert's claimWindowSecs (CLAIM_WINDOW=3600).
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2 * SKEW + 1, SKEW);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, 1, 255, 255, 1);
        // Pre-M2 this reverted BadConfig (cert.claimWindowSecs > live max); now
        // it uses the lock-time snapshot and succeeds.
        game.openClaim(cert, cp, _liveSigs(cert), _cpSigs(cp));
        assertEq(uint256(_status(id)), uint256(CrossChainGame.Status.Claiming), "claim opened despite shrunk config");
    }

    function test_claimPath_committerWinsAfterWindow() public {
        bytes32 id = keccak256("m11");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        // step 1: only first committer (P1 = local) committed.
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, 1, 255, 255, 1);
        game.openClaim(cert, cp, _liveSigs(cert), _cpSigs(cp));

        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(id);

        _warpPastClaimWindow();
        uint256 before = player.balance;
        game.settleClaim(id);
        // P1 (local) wins both stakes: own stake + tranche (credited).
        assertEq(player.balance + game.withdrawable(player), before + STAKE + tranche);
    }

    function test_supersede_higherStepCountReplacesClaim() public {
        bytes32 id = keccak256("m12");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);
        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);

        // Open with step 1 (P1 committer wins).
        CertLib.Checkpoint memory cp1 = _checkpoint(liveDigest, 1, 255, 255, 1);
        game.openClaim(cert, cp1, _liveSigs(cert), _cpSigs(cp1));

        // Supersede with terminal step 4 where P2 actually won.
        CertLib.Checkpoint memory cp4 = _checkpoint(liveDigest, 4, 0, 1, 1); // p2 correct
        game.supersedeClaim(cert, cp4, _cpSigs(cp4));

        _warpPastClaimWindow();
        uint256 before = player.balance;
        game.settleClaim(id);
        // Local P1 lost the superseding terminal outcome → no payout.
        assertEq(player.balance, before, "superseded to a loss");
    }

    function test_supersede_lowerStepCount_reverts() public {
        bytes32 id = keccak256("m13");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp3 = _checkpoint(liveDigest, 3, 1, 255, 1);
        game.openClaim(cert, cp3, _liveSigs(cert), _cpSigs(cp3));
        CertLib.Checkpoint memory cp1 = _checkpoint(liveDigest, 1, 255, 255, 1);
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.supersedeClaim(cert, cp1, _cpSigs(cp1));
    }

    // --- equivocation ----------------------------------------------------

    function test_equivocation_selfEquivocationReverts_counterEquivocationWins() public {
        bytes32 id = keccak256("m14");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);
        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);

        // Two distinct step-2 checkpoints both signed by the local session key
        // MUST revert so a player cannot manufacture self-equivocation to DoS settle.
        CertLib.Checkpoint memory a = _checkpoint(liveDigest, 2, 255, 255, 1);
        CertLib.Checkpoint memory b = _checkpoint(liveDigest, 2, 255, 255, 2); // differs
        bytes memory localA = _sign(localSessionPk, CertLib.checkpointDigest(a));
        bytes memory localB = _sign(localSessionPk, CertLib.checkpointDigest(b));
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.submitEquivocationProof(cert, a, b, localA, localB);

        // Counterparty equivocation proof succeeds and awards the local player.
        bytes memory counterA = _sign(counterSessionPk, CertLib.checkpointDigest(a));
        bytes memory counterB = _sign(counterSessionPk, CertLib.checkpointDigest(b));
        game.submitEquivocationProof(cert, a, b, counterA, counterB);
        _warpPastClaimWindow();
        uint256 before = player.balance + game.withdrawable(player);
        game.settleClaim(id);
        assertEq(
            player.balance + game.withdrawable(player),
            before + STAKE + tranche,
            "counterparty equivocation awards local player"
        );
    }

    function test_equivocation_stepCountMismatch_reverts() public {
        bytes32 id = keccak256("eqStepMismatch");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);
        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        CertLib.Checkpoint memory a = _checkpoint(ld, 2, 255, 255, 1);
        CertLib.Checkpoint memory b = _checkpoint(ld, 3, 1, 255, 1);
        bytes memory counterA = _sign(counterSessionPk, CertLib.checkpointDigest(a));
        bytes memory counterB = _sign(counterSessionPk, CertLib.checkpointDigest(b));

        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.submitEquivocationProof(cert, a, b, counterA, counterB);
    }

    /// Regression (review finding): an honest player who legitimately filed a
    /// claim that currently shows them LOSING on timeout must still WIN if the
    /// counterparty is then proven to equivocate — the old localAlreadySlashed
    /// heuristic wrongly downgraded this to both-forfeit.
    function test_counterEquivocation_afterLosingClaim_localStillWins() public {
        bytes32 id = keccak256("eqC");
        uint128 tranche = STAKE;
        _fund(id, true); // local is P1
        _lock(id, tranche);
        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        // Open a claim that shows local (P1) losing: step-1 where the
        // counterparty (P2) was the sole committer → TIMEOUT_P2_WINS.
        CertLib.Checkpoint memory losing = _checkpoint(ld, 1, 255, 255, 2);
        game.openClaim(cert, losing, _liveSigs(cert), _cpSigs(losing));

        // Now prove the COUNTERPARTY equivocated.
        CertLib.Checkpoint memory a = _checkpoint(ld, 2, 255, 255, 1);
        CertLib.Checkpoint memory b = _checkpoint(ld, 2, 255, 255, 2);
        game.submitEquivocationProof(
            cert,
            a,
            b,
            _sign(counterSessionPk, CertLib.checkpointDigest(a)),
            _sign(counterSessionPk, CertLib.checkpointDigest(b))
        );

        _warpPastClaimWindow();
        uint256 before = player.balance;
        game.settleClaim(id);
        // Local P1 should WIN outright: own stake + tranche.
        assertEq(
            player.balance + game.withdrawable(player),
            before + STAKE + tranche,
            "honest local wins on counter-equivocation"
        );
    }

    // --- fuzz: every terminal outcome conserves value --------------------

    function testFuzz_conservation_acrossAllOutcomes(uint8 rawKind, bool playerIsP1, uint128 trancheSeed) public {
        uint8 kind = rawKind % 9; // 0..8 valid outcome kinds
        uint128 tranche = uint128(bound(trancheSeed, 1, MAX_TRANCHE));
        bytes32 id = keccak256(abi.encode(rawKind, playerIsP1, trancheSeed));

        _fund(id, playerIsP1);
        _lock(id, tranche);

        uint256 contractBefore = address(game).balance;

        CertLib.MatchLiveCert memory cert = _cert(id, playerIsP1, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcome(id, liveDigest, kind);
        oc.stepCount = CertLib.TERMINAL_STEP_COUNT;
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));

        // Push-preferred (M1): settle now PUSHES an EOA player's payout out of the
        // contract immediately (`player` is an EOA, so it is pushed, not credited;
        // a reverting recipient would fall back to the ledger instead). Whatever
        // was pushed left BOTH the held ETH and the ledger, so the tracked-balance
        // reconciliation still holds exactly across held + pushed.
        assertLe(address(game).balance, contractBefore, "settle never GAINS ether");
        assertEq(
            address(game).balance,
            game.poolFree() + game.poolLocked() + game.prizePoolWei() + game.withdrawable(player)
                + game.withdrawable(treasury),
            "tracked balances reconcile (held ETH == pool + prize + credits; a pushed payout already left)"
        );
    }

    // --- regression: audit findings (2026-06-17) -------------------------

    /// Finding #1: after the backstop opens, BOTH settleClaim and refundTimeout
    /// are live on a Claiming match. refundTimeout must realize the proven claim
    /// (stake + tranche for a winner), never a flat stake-only refund that a
    /// griefer could use to strip the winner's tranche back into the pool.
    function test_refundTimeout_onClaiming_realizesClaimNotFlatRefund() public {
        bytes32 id = keccak256("m_claimrace");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        // P1 (local) is the sole committer → committer wins both stakes.
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, 1, 255, 255, 1);
        game.openClaim(cert, cp, _liveSigs(cert), _cpSigs(cp));

        // Warp past the backstop so refundTimeout is also callable.
        vm.warp(block.timestamp + 2 days + 8 * CLAIM_WINDOW + 2 * SKEW + 1);

        // A griefer (not the winner) calls refundTimeout instead of settleClaim.
        uint256 before = player.balance;
        vm.prank(makeAddr("griefer"));
        game.refundTimeout(id);

        assertEq(
            player.balance + game.withdrawable(player),
            before + STAKE + tranche,
            "winning claim realized, tranche not stripped"
        );
        assertEq(uint256(_status(id)), uint256(CrossChainGame.Status.ClaimSettled));
    }

    /// Finding #2: the refund backstop is snapshotted at lock time, so a later
    /// setConfig that lowers maxClaimWindowSecs/skew cannot pull refundTimeout
    /// ahead of a still-open claim window.
    function test_setConfig_cannotPullRefundTimeoutBeforeSnapshot() public {
        bytes32 id = keccak256("m_setconfig");
        _fund(id, true);
        _lock(id, STAKE);
        uint256 matchDeadline = block.timestamp + 2 days; // _fund used this
        uint256 snapshotOpensAt = matchDeadline + 8 * CLAIM_WINDOW + 2 * SKEW;

        // Owner shrinks window + skew to the minimum valid values (121, 60) AFTER the lock.
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 121, 60);

        // A non-snapshotted opensAt would be matchDeadline + 8*121 + 2*60 = +1088; warp
        // past that but before the snapshot (matchDeadline + 8*3600 + 1800) — the
        // snapshot still gates the refund.
        vm.warp(matchDeadline + 1200);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundTimeout(id);

        vm.warp(snapshotOpensAt + 1);
        uint256 before = player.balance;
        game.refundTimeout(id);
        assertEq(
            player.balance + game.withdrawable(player), before + STAKE, "refund only after the snapshotted backstop"
        );
    }

    /// Finding #4: key separation enforced — the certificate signer can never be
    /// the owner/upgrade authority or the treasury. Enforced at initialize now.
    function test_initialize_rejectsOperatorEqualsOwner() public {
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        _proxy(owner, owner, treasury);
    }

    function test_initialize_rejectsOperatorEqualsTreasury() public {
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        _proxy(owner, treasury, treasury);
    }

    /// UUPS: only the owner may upgrade, and the upgrade preserves ALL state —
    /// the float pool, config, chain tag, ownership, and any live match escrow.
    function test_upgradePreservesStateAndIsOwnerOnly() public {
        // Dirty state: an open, locked match sits in escrow across the upgrade.
        bytes32 id = keccak256("upgrade-live-match");
        _fund(id, true);
        _lock(id, STAKE);
        uint256 poolFreeBefore = game.poolFree();
        uint256 poolLockedBefore = game.poolLocked();

        address v2 = address(new CrossChainGameV2Probe());

        // A non-owner cannot upgrade.
        vm.prank(player);
        vm.expectRevert();
        game.upgradeToAndCall(v2, "");

        // The owner can.
        vm.prank(owner);
        game.upgradeToAndCall(v2, "");

        assertEq(CrossChainGameV2Probe(payable(address(game))).versionTag(), "v2", "logic swapped");
        assertEq(game.owner(), owner, "owner survived");
        assertEq(game.chainTag(), CHAIN_TAG, "chain tag survived");
        assertEq(game.stakeWei(), STAKE, "config survived");
        assertEq(game.poolFree(), poolFreeBefore, "float pool survived");
        assertEq(game.poolLocked(), poolLockedBefore, "locked tranche survived");
        (CrossChainGame.Status status,,,,,,,,,,,,,,,,) = game.matches(id);
        assertEq(uint8(status), uint8(CrossChainGame.Status.Locked), "the live match survived the upgrade");
    }

    function test_setConfig_rejectsOperatorEqualsOwner() public {
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(owner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);
    }

    /// Finding #5: on the operator-less contested path, a TERMINAL claim
    /// checkpoint whose matchup is not bound to the cert's commitment is
    /// rejected — two colluding players cannot settle a fabricated matchup.
    function test_openClaim_unboundMatchup_reverts() public {
        bytes32 id = keccak256("m_matchupbind");
        uint128 tranche = STAKE;
        _fund(id, true);
        _lock(id, tranche);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        // Terminal checkpoint with a forged rMatchup that does NOT open the
        // commitment (both players co-sign it, but the binding check fails).
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, 4, 0, 1, 1);
        cp.rMatchup = bytes32(uint256(0xBEEF));
        vm.expectRevert(CrossChainGame.CertMismatch.selector);
        game.openClaim(cert, cp, _liveSigs(cert), _cpSigs(cp));
    }

    // --- Phase 4.1 hardening: CRIT-10, HIGH-18, MED-13 -------------------

    function test_proveLocalEquivocation_slashesImmediatelyAndBlocksTimeoutAndUnilateralClaim() public {
        bytes32 id = keccak256("local-eq-immediate");
        uint128 tranche = STAKE;
        _fund(id, true); // local player is P1
        _lock(id, tranche);

        CertLib.MatchLiveCert memory cert = _cert(id, true, tranche);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        // Local player signs two distinct step-2 checkpoints.
        CertLib.Checkpoint memory cpA = _checkpoint(ld, 2, 255, 255, 1);
        CertLib.Checkpoint memory cpB = _checkpoint(ld, 2, 255, 255, 2);
        bytes memory sigA = _sign(localSessionPk, CertLib.checkpointDigest(cpA));
        bytes memory sigB = _sign(localSessionPk, CertLib.checkpointDigest(cpB));

        uint256 poolFreeBefore = game.poolFree();
        uint256 treasuryBefore = game.withdrawable(treasury);

        vm.expectEmit(true, true, false, true, address(game));
        emit CrossChainGame.LocalEquivocationProven(id, localSession, CertLib.TIMEOUT_P2_WINS);
        game.proveLocalEquivocation(id, cpA, cpB, sigA, sigB);

        assertTrue(game.localEquivocated(id), "localEquivocated recorded");
        assertEq(uint8(_status(id)), uint8(CrossChainGame.Status.Claiming), "moved to Claiming");

        // Equivocating local player is blocked from unilateral claim, supersede, mutual settle, and timeout refund.
        CertLib.Checkpoint memory cp1 = _checkpoint(ld, 1, 255, 255, 1);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.openClaim(cert, cp1, _liveSigs(cert), _cpSigs(cp1));

        CertLib.Checkpoint memory cp4 = _checkpoint(ld, 4, 1, 0, 1);
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.supersedeClaim(cert, cp4, _cpSigs(cp4));

        CertLib.OutcomeCert memory oc = _outcome(id, ld, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.settle(cert, oc, _liveSigs(cert), _ocSigs(oc));

        // Even if warped past timeoutOpensAt on a snapshot, refundTimeout reverts for local equivocator.
        uint256 snap = vm.snapshotState();
        vm.warp(block.timestamp + 30 days);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.refundTimeout(id);
        vm.revertToState(snap);

        // Counterparty / relayer settles IMMEDIATELY without waiting out claimWindowEnd!
        uint256 playerBefore = player.balance + game.withdrawable(player);
        game.settleClaim(id);

        assertEq(uint8(_status(id)), uint8(CrossChainGame.Status.ClaimSettled));
        assertEq(player.balance + game.withdrawable(player), playerBefore, "equivocating local receives 0");

        // P1-01: LoseAll reimburses 100% of stake to operator pool, 0 to treasury.
        assertEq(game.withdrawable(treasury), treasuryBefore, "no treasury skim on LoseAll");
        assertEq(game.poolFree(), poolFreeBefore + tranche + STAKE, "pool recovers tranche + full stake");
        assertEq(game.poolLocked(), 0, "locked tranche cleared");
    }

    function test_proveLocalEquivocation_andCounterEquivocation_bothForfeitOrderIndependent() public {
        // Order A: local equivocation first, then counter equivocation.
        bytes32 idA = keccak256("both-eq-A");
        _fund(idA, true);
        _lock(idA, STAKE);
        CertLib.MatchLiveCert memory certA = _cert(idA, true, STAKE);
        bytes32 ldA = CertLib.matchLiveDigest(certA);
        CertLib.Checkpoint memory a1 = _checkpoint(ldA, 2, 255, 255, 1);
        CertLib.Checkpoint memory b1 = _checkpoint(ldA, 2, 255, 255, 2);

        game.proveLocalEquivocation(
            idA,
            a1,
            b1,
            _sign(localSessionPk, CertLib.checkpointDigest(a1)),
            _sign(localSessionPk, CertLib.checkpointDigest(b1))
        );
        game.submitEquivocationProof(
            certA,
            a1,
            b1,
            _sign(counterSessionPk, CertLib.checkpointDigest(a1)),
            _sign(counterSessionPk, CertLib.checkpointDigest(b1))
        );
        (,,,,,,,,,,,,,,, uint8 bestA,) = game.matches(idA);
        assertEq(bestA, CertLib.TIMEOUT_BOTH_FORFEIT, "local then counter -> both forfeit");

        // Order B: counter equivocation first, then local equivocation.
        bytes32 idB = keccak256("both-eq-B");
        _fund(idB, true);
        _lock(idB, STAKE);
        CertLib.MatchLiveCert memory certB = _cert(idB, true, STAKE);
        bytes32 ldB = CertLib.matchLiveDigest(certB);
        CertLib.Checkpoint memory a2 = _checkpoint(ldB, 2, 255, 255, 1);
        CertLib.Checkpoint memory b2 = _checkpoint(ldB, 2, 255, 255, 2);

        game.submitEquivocationProof(
            certB,
            a2,
            b2,
            _sign(counterSessionPk, CertLib.checkpointDigest(a2)),
            _sign(counterSessionPk, CertLib.checkpointDigest(b2))
        );
        game.proveLocalEquivocation(
            idB,
            a2,
            b2,
            _sign(localSessionPk, CertLib.checkpointDigest(a2)),
            _sign(localSessionPk, CertLib.checkpointDigest(b2))
        );
        (,,,,,,,,,,,,,,, uint8 bestB,) = game.matches(idB);
        assertEq(bestB, CertLib.TIMEOUT_BOTH_FORFEIT, "counter then local -> both forfeit");
    }

    function test_proveLocalEquivocation_rejectsWrongSignerSameDigestOrStepMismatch() public {
        bytes32 id = keccak256("local-eq-rejects");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        CertLib.Checkpoint memory cpA = _checkpoint(ld, 2, 255, 255, 1);
        CertLib.Checkpoint memory cpB = _checkpoint(ld, 2, 255, 255, 2);
        CertLib.Checkpoint memory cpStep3 = _checkpoint(ld, 3, 1, 255, 1);

        // Step mismatch -> BadOutcome.
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.proveLocalEquivocation(
            id,
            cpA,
            cpStep3,
            _sign(localSessionPk, CertLib.checkpointDigest(cpA)),
            _sign(localSessionPk, CertLib.checkpointDigest(cpStep3))
        );

        // Identical checkpoint digest -> BadOutcome.
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.proveLocalEquivocation(
            id,
            cpA,
            cpA,
            _sign(localSessionPk, CertLib.checkpointDigest(cpA)),
            _sign(localSessionPk, CertLib.checkpointDigest(cpA))
        );

        // Signed by counterparty instead of local session key -> BadSignature.
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.proveLocalEquivocation(
            id,
            cpA,
            cpB,
            _sign(counterSessionPk, CertLib.checkpointDigest(cpA)),
            _sign(counterSessionPk, CertLib.checkpointDigest(cpB))
        );
    }

    /// P0-01 attack trace 1: filing `openClaim(step 1)` right at its fixed global
    /// step deadline (`D + 2*W`) MUST still guarantee a full `CLAIM_WINDOW`
    /// challenge period for any higher step (`D + 3*W..D + 5*W`) and keep
    /// `settleClaim` locked until `D + 7*W` (no 0-second challenge window).
    function test_P0_01_openClaimAtWindowEnd_grantsFullChallengeWindow() public {
        bytes32 id = keccak256("zero-sec-window-attack");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        (,,,,,,,,,, uint64 matchDeadline,, uint64 settleOpen,,,, uint64 timeoutOpens) = game.matches(id);
        assertEq(settleOpen, matchDeadline + 8 * CLAIM_WINDOW, "fixed global settlement-open boundary D + 8*W");
        uint64 step1Deadline = matchDeadline + 2 * CLAIM_WINDOW;
        vm.warp(step1Deadline);

        CertLib.Checkpoint memory cp1 = _checkpoint(ld, 1, 255, 255, 1);
        vm.expectEmit(true, false, false, true, address(game));
        emit CrossChainGame.ClaimOpened(id, CertLib.TIMEOUT_P1_WINS, settleOpen);
        game.openClaim(cert, cp1, _liveSigs(cert), _cpSigs(cp1));

        (,,,,,,,,,,,, uint64 afterOpen,,,, uint64 timeoutOpensAfter) = game.matches(id);
        assertEq(afterOpen, settleOpen, "openClaim preserves fixed global D + 8*W settlement boundary");
        assertEq(timeoutOpensAfter, timeoutOpens, "timeout backstop stays pinned");
        assertGe(timeoutOpensAfter, afterOpen + 2 * uint64(SKEW), "timeout backstop strictly follows settleOpen");

        // Immediate settleClaim right after step-1 deadline MUST revert.
        vm.warp(step1Deadline + 1);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(id);
    }

    /// P0-01 attack trace 2: opening `cp1` early cannot burn away later step windows;
    /// `supersedeClaim(cp3)` at `D + 4*W` and `submitEquivocationProof` at `D + 6*W`
    /// both succeed with full `>= CLAIM_WINDOW` response windows, while `stepCount > 4`
    /// and duplicate `submitEquivocationProof` are rejected.
    function test_P0_01_burnedExtensionCannotStripResponseWindow_and_stepsAreBounded() public {
        // openClaim rejects stepCount > TERMINAL_STEP_COUNT (4).
        bytes32 idBad = keccak256("open-step-5");
        _fund(idBad, true);
        _lock(idBad, STAKE);
        CertLib.MatchLiveCert memory certBad = _cert(idBad, true, STAKE);
        bytes32 ldBad = CertLib.matchLiveDigest(certBad);
        CertLib.Checkpoint memory badOpenCp = _checkpoint(ldBad, 5, 1, 0, 1);
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.openClaim(certBad, badOpenCp, _liveSigs(certBad), _cpSigs(badOpenCp));

        bytes32 id = keccak256("burned-extension-attack");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        (,,,,,,,,,, uint64 matchDeadline,, uint64 settleOpen,,,,) = game.matches(id);
        assertEq(settleOpen, matchDeadline + 8 * CLAIM_WINDOW);

        // Attacker opens cp1 at t = matchDeadline + 1: claimWindowEnd remains fixed at D + 8*W.
        vm.warp(matchDeadline + 1);
        CertLib.Checkpoint memory cp1 = _checkpoint(ld, 1, 255, 255, 1);
        game.openClaim(cert, cp1, _liveSigs(cert), _cpSigs(cp1));
        (,,,,,,,,,,,, uint64 endAfterOpen,,,,) = game.matches(id);
        assertEq(endAfterOpen, settleOpen);

        // Step count > TERMINAL_STEP_COUNT (4) must revert BadOutcome.
        CertLib.Checkpoint memory cp5 = _checkpoint(ld, 5, 1, 0, 1);
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.supersedeClaim(cert, cp5, _cpSigs(cp5));

        // Superseding with cp3 right at its fixed global step-3 deadline (`D + 4*W`) succeeds!
        vm.warp(matchDeadline + 4 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3 = _checkpoint(ld, 3, 1, 255, 1);
        game.supersedeClaim(cert, cp3, _cpSigs(cp3));
        (,,,,,,,,,,,, uint64 endAfterSupersede,,,, uint64 timeoutAfterSupersede) = game.matches(id);
        assertEq(endAfterSupersede, settleOpen, "settlement boundary remains fixed across legs");
        assertGe(timeoutAfterSupersede, endAfterSupersede + 2 * uint64(SKEW));

        // Counterparty equivocation proof right at fixed dispute-close (`D + 7*W`) succeeds!
        vm.warp(matchDeadline + 7 * CLAIM_WINDOW);
        CertLib.Checkpoint memory eqA = _checkpoint(ld, 2, 255, 255, 1);
        CertLib.Checkpoint memory eqB = _checkpoint(ld, 2, 255, 255, 2);
        bytes memory sigA = _sign(counterSessionPk, CertLib.checkpointDigest(eqA));
        bytes memory sigB = _sign(counterSessionPk, CertLib.checkpointDigest(eqB));
        game.submitEquivocationProof(cert, eqA, eqB, sigA, sigB);

        (,,,,,,,,,,,, uint64 endAfterEq,,,, uint64 timeoutAfterEq) = game.matches(id);
        assertEq(endAfterEq, settleOpen, "full W margin remains between dispute close (7W) and settle open (8W)");
        assertGe(timeoutAfterEq, endAfterEq + 2 * uint64(SKEW));

        // Calling submitEquivocationProof a second time MUST revert InvalidStatus.
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.submitEquivocationProof(cert, eqA, eqB, sigA, sigB);
    }

    function test_EVM10_governanceHardening_zeroOwnerRenounceAndAcceptSeparation() public {
        // initialize rejects address(0) owner.
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        _proxy(address(0), operatorSigner, treasury);

        // renounceOwnership reverts on UUPS proxy.
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.renounceOwnership();
        assertEq(game.owner(), owner, "owner intact");

        // acceptOwnership rejects operatorSigner to preserve key separation.
        vm.prank(owner);
        game.transferOwnership(operatorSigner);
        vm.prank(operatorSigner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.acceptOwnership();
        assertEq(game.owner(), owner, "operator cannot become owner");
    }

    function test_settle_symmetricGuard_allowsClaimingWithoutEquivocation_blocksWithEquivocation() public {
        // Case 1: Status.Claiming with NO equivocation -> mutual OutcomeCert settle succeeds!
        bytes32 idClean = keccak256("settle-from-claiming-clean");
        _fund(idClean, true);
        _lock(idClean, STAKE);
        CertLib.MatchLiveCert memory certClean = _cert(idClean, true, STAKE);
        bytes32 ldClean = CertLib.matchLiveDigest(certClean);
        CertLib.Checkpoint memory cp1 = _checkpoint(ldClean, 1, 255, 255, 2); // P2 winning timeout claim
        game.openClaim(certClean, cp1, _liveSigs(certClean), _cpSigs(cp1));
        assertEq(uint8(_status(idClean)), uint8(CrossChainGame.Status.Claiming));

        CertLib.OutcomeCert memory ocClean = _outcome(idClean, ldClean, CertLib.HETERO_P1_WINS);
        uint256 before = player.balance + game.withdrawable(player);
        game.settle(certClean, ocClean, _liveSigs(certClean), _ocSigs(ocClean));
        assertEq(uint8(_status(idClean)), uint8(CrossChainGame.Status.Settled), "settled cleanly from Claiming");
        assertEq(player.balance + game.withdrawable(player), before + 2 * STAKE, "winner paid");

        // Case 2 (CRIT-1): Status.Claiming with counterEquivocated == true -> 3-of-3 OutcomeCert
        // settle STILL SUCCEEDS so a counterparty cannot DoS honest settlement by self-equivocating!
        bytes32 idCounterEq = keccak256("settle-from-claiming-counter-eq");
        _fund(idCounterEq, true);
        _lock(idCounterEq, STAKE);
        CertLib.MatchLiveCert memory certEq = _cert(idCounterEq, true, STAKE);
        bytes32 ldEq = CertLib.matchLiveDigest(certEq);
        CertLib.Checkpoint memory a = _checkpoint(ldEq, 2, 255, 255, 1);
        CertLib.Checkpoint memory b = _checkpoint(ldEq, 2, 255, 255, 2);
        game.submitEquivocationProof(
            certEq,
            a,
            b,
            _sign(counterSessionPk, CertLib.checkpointDigest(a)),
            _sign(counterSessionPk, CertLib.checkpointDigest(b))
        );

        uint256 poolFreeBefore = game.poolFree();
        CertLib.OutcomeCert memory ocEq = _outcome(idCounterEq, ldEq, CertLib.HETERO_P2_WINS);
        game.settle(certEq, ocEq, _liveSigs(certEq), _ocSigs(ocEq));
        assertEq(
            uint8(_status(idCounterEq)), uint8(CrossChainGame.Status.Settled), "counter-eq overridden by 3-of-3 cert"
        );
        assertEq(game.poolFree(), poolFreeBefore + 2 * STAKE, "LoseAll OutcomeCert reimburses float pool");
    }

    /// SF1: Even when Leg A exercises every legal step up to its fixed global
    /// deadline (`open(0)` at `D + 1*W`, `supersede(1..=4)` at `D + 2*W..D + 5*W`,
    /// `submitEquivocationProof` at `D + 6*W`, settle open at `D + 7*W`), an
    /// untouched Locked Leg B cannot call `refundTimeout` until strictly after
    /// `D + 7*W + 2*SKEW`.
    function test_SF1_crossLegTimeoutOpensAt_neverRacesWorstCaseClaimChain() public {
        bytes32 idA = keccak256("sf1-leg-a-worst-case");
        bytes32 idB = keccak256("sf1-leg-b-untouched");
        _fund(idA, true);
        _lock(idA, STAKE);
        _fund(idB, false);
        _lock(idB, STAKE);

        CertLib.MatchLiveCert memory certA = _cert(idA, true, STAKE);
        bytes32 ldA = CertLib.matchLiveDigest(certA);
        (,,,,,,,,,, uint64 matchDeadline,, uint64 settleOpen,,,,) = game.matches(idA);
        (,,,,,,,,,,,,,,,, uint64 legBTimeoutOpens) = game.matches(idB);
        assertEq(settleOpen, matchDeadline + 8 * CLAIM_WINDOW);

        // 1) openClaim(step 0) right at D + 1*W
        vm.warp(matchDeadline + CLAIM_WINDOW);
        CertLib.Checkpoint memory cp0 = _checkpoint(ldA, 0, 255, 255, 0);
        game.openClaim(certA, cp0, _liveSigs(certA), _cpSigs(cp0));
        (,,,,,,,,,,,, uint64 curEnd,,,,) = game.matches(idA);
        assertEq(curEnd, settleOpen);

        // 2..5) supersedeClaim(steps 1..=4), each right at its fixed global step deadline D + (step+1)*W
        uint8[4] memory p1Guesses = [uint8(255), uint8(255), uint8(1), uint8(1)];
        uint8[4] memory p2Guesses = [uint8(255), uint8(255), uint8(255), uint8(0)];
        for (uint8 step = 1; step <= 4; step++) {
            vm.warp(matchDeadline + (uint64(step) + 1) * CLAIM_WINDOW);
            CertLib.Checkpoint memory cp = _checkpoint(ldA, step, p1Guesses[step - 1], p2Guesses[step - 1], 1);
            game.supersedeClaim(certA, cp, _cpSigs(cp));
            (,,,,,,,,,,,, curEnd,,,,) = game.matches(idA);
            assertEq(curEnd, settleOpen);
        }

        // 6) submitEquivocationProof right at fixed dispute-close D + 7*W
        vm.warp(matchDeadline + 7 * CLAIM_WINDOW);
        CertLib.Checkpoint memory eqA = _checkpoint(ldA, 2, 255, 255, 1);
        CertLib.Checkpoint memory eqB = _checkpoint(ldA, 2, 255, 255, 2);
        game.submitEquivocationProof(
            certA,
            eqA,
            eqB,
            _sign(counterSessionPk, CertLib.checkpointDigest(eqA)),
            _sign(counterSessionPk, CertLib.checkpointDigest(eqB))
        );
        (,,,,,,,,,,,, uint64 finalLegAEnd,,,,) = game.matches(idA);
        assertEq(finalLegAEnd, matchDeadline + 8 * CLAIM_WINDOW, "fixed global leg A settle boundary is D + 8*W");

        // Untouched Locked Leg B's timeoutOpensAt is strictly >= finalLegAEnd + 2*SKEW,
        // so Leg B CANNOT flat-refund anywhere inside Leg A's claim window + skew.
        assertGe(legBTimeoutOpens, finalLegAEnd + 2 * uint64(SKEW), "Leg B never races Leg A worst-case claim");
        vm.warp(finalLegAEnd + 2 * uint64(SKEW));
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundTimeout(idB);

        // 1 second after timeoutOpensAt, Leg B cleanly refunds.
        vm.warp(legBTimeoutOpens + 1);
        game.refundTimeout(idB);
        assertEq(uint8(_status(idB)), uint8(CrossChainGame.Status.RefundedTimeout));
    }

    function test_storageLayout_preExistingSlotsPinned() public {
        assertEq(address(uint160(uint256(vm.load(address(game), bytes32(uint256(0)))))), owner, "slot 0: _owner");
        assertEq(vm.load(address(game), bytes32(uint256(4))), CHAIN_TAG, "slot 4: chainTag");
        assertEq(uint256(vm.load(address(game), bytes32(uint256(6)))), game.poolFree(), "slot 6: poolFree");

        bytes32 probeId = keccak256("xchain-slot-probe");
        vm.store(address(game), keccak256(abi.encode(probeId, uint256(13))), bytes32(uint256(1)));
        assertTrue(game.localEquivocated(probeId), "slot 13: localEquivocated");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(14))), bytes32(uint256(1)));
        assertTrue(game.claimExtended(probeId), "slot 14: claimExtended");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(15))), bytes32(uint256(1)));
        assertTrue(game.lateMirrorClaim(probeId), "slot 15: lateMirrorClaim");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(16))), bytes32(uint256(1)));
        assertTrue(game.mirrorLockClamped(probeId), "slot 16: mirrorLockClamped");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(17))), bytes32(uint256(900)));
        assertEq(game.matchSkewMarginSecs(probeId), 900, "slot 17: matchSkewMarginSecs");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(18))), bytes32(uint256(1234)));
        assertEq(game.matchShortfallWei(probeId), 1234, "slot 18: matchShortfallWei");

        vm.store(address(game), keccak256(abi.encode(player, uint256(19))), bytes32(uint256(5678)));
        assertEq(game.shortfallOwed(player), 5678, "slot 19: shortfallOwed");

        vm.store(address(game), bytes32(uint256(20)), bytes32(uint256(9999)));
        assertEq(game.totalShortfallWei(), 9999, "slot 20: totalShortfallWei");

        vm.store(address(game), bytes32(uint256(21)), bytes32(uint256(4321)));
        assertEq(game.totalPendingShortfallWei(), 4321, "slot 21: totalPendingShortfallWei");

        vm.store(address(game), keccak256(abi.encode(probeId, uint256(22))), bytes32(uint256(7200)));
        assertEq(game.matchMaxClaimWindowSecs(probeId), 7200, "slot 22: matchMaxClaimWindowSecs");

        vm.prank(owner);
        game.setLockOperator(lockOp);
        assertEq(
            address(uint160(uint256(vm.load(address(game), bytes32(uint256(23)))))), lockOp, "slot 23: lockOperator"
        );
    }

    /// Cross-chain clock-skew / late-supersede float-drain regression test:
    /// 1) Past `stepClaimDeadline(step 1) = D + 2*W`, a local `WinAll` `openClaim`
    ///    MUST revert `DeadlinePassed`, while a local `LoseAll` mirror `openClaim`
    ///    SUCCEEDS up to `min(D + (k+2)*W, D + 6*W)`, marks `lateMirrorClaim[id] = true`,
    ///    blocks `refundTimeout` flat-refund, and reimburses 100% of stake to the pool.
    /// 2) If a stale `LoseAll` `cp1` is filed in the late mirror window (`D + 3*W`),
    ///    an honest player superseding with a higher-step `WinAll` `cp3` in Branch C
    ///    (past `stepEnd(3) = D + 4*W`, up to `D + 6*W`) gets capped to
    ///    `HOMOG_BOTH_CORRECT` (`KeepStake`: 100% stake back, 0 tranche drawn).
    /// 3) Strictly past the late-mirror deadline, even `LoseAll` reverts `DeadlinePassed`.
    function test_clockSkew_lateMirrorOpenClaim_blocksFloatDrain_and_capsWinAllSupersede() public {
        uint256 baseSnap = vm.snapshotState();

        // Case 1: Clock-skew / late-supersede LoseAll mirror blocks RefundedTimeout float drain.
        bytes32 idMirror = keccak256("clock-skew-late-mirror-lose");
        _fund(idMirror, false); // local player is P2
        _lock(idMirror, STAKE);
        CertLib.MatchLiveCert memory certM = _cert(idMirror, false, STAKE);
        bytes32 ldM = CertLib.matchLiveDigest(certM);
        (,,,,,,,,,, uint64 matchDeadlineM,, uint64 settleOpenM,,,, uint64 timeoutOpensAt) = game.matches(idMirror);
        uint64 step1End = matchDeadlineM + 2 * CLAIM_WINDOW;

        // Warp 2 seconds past step-1 deadline (`D + 2*W + 2`).
        vm.warp(step1End + 2);

        // Local WinAll (TIMEOUT_P2_WINS for P2) MUST be rejected past step-1 deadline.
        CertLib.Checkpoint memory cpLocalWin = _checkpoint(ldM, 1, 255, 255, 2);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.openClaim(certM, cpLocalWin, _liveSigs(certM), _cpSigs(cpLocalWin));

        // Local LoseAll (TIMEOUT_P1_WINS for P2 — exact mirror of P1's WinAll on Solana) SUCCEEDS!
        CertLib.Checkpoint memory cpLocalLose = _checkpoint(ldM, 1, 255, 255, 1);
        game.openClaim(certM, cpLocalLose, _liveSigs(certM), _cpSigs(cpLocalLose));
        assertTrue(game.lateMirrorClaim(idMirror), "lateMirrorClaim recorded");
        assertEq(uint8(_status(idMirror)), uint8(CrossChainGame.Status.Claiming));

        (,,,,,,,,,,,, uint64 afterOpenEnd,,,,) = game.matches(idMirror);
        assertEq(afterOpenEnd, settleOpenM, "claimWindowEnd stays fixed at D + 8*W");

        uint256 poolFreeBefore = game.poolFree();
        vm.warp(settleOpenM + 1);
        game.settleClaim(idMirror);
        assertEq(uint8(_status(idMirror)), uint8(CrossChainGame.Status.ClaimSettled));
        // Operator pool recovers both locked tranche AND full loser stake (0-net float drift).
        assertEq(game.poolFree(), poolFreeBefore + 2 * STAKE, "pool reimbursed stake + released tranche");

        // Case 2: Honest player rebutting a stale late-mirror LoseAll (`cp1` at `D + 3*W`)
        // with a higher-step WinAll `cp3` in Branch C (past `stepEnd(3) = D + 4*W`,
        // `<= D + 6*W`) recovers 100% of stake (`KeepStake`) with 0 operator float drawn!
        vm.revertToState(baseSnap);
        bytes32 idCap = keccak256("clock-skew-late-mirror-supersede-cap");
        _fund(idCap, false); // local player is P2
        _lock(idCap, STAKE);
        CertLib.MatchLiveCert memory certC = _cert(idCap, false, STAKE);
        bytes32 ldC = CertLib.matchLiveDigest(certC);
        (,,,,,,,,,, uint64 matchDeadlineC,, uint64 settleOpenC,,,,) = game.matches(idCap);

        vm.warp(matchDeadlineC + 3 * CLAIM_WINDOW); // late mirror window for step 1 (> D + 2*W, <= D + 3*W)
        CertLib.Checkpoint memory cpStaleLose = _checkpoint(ldC, 1, 255, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        game.openClaim(certC, cpStaleLose, _liveSigs(certC), _cpSigs(cpStaleLose));
        assertTrue(game.lateMirrorClaim(idCap));

        // Warp strictly past step-3 deadline (`D + 4*W + 1`, inside Branch C <= D + 6*W):
        // local P2 supersedes with step-3 TIMEOUT_P2_WINS (WinAll for P2) -> capped to HOMOG_BOTH_CORRECT!
        vm.warp(matchDeadlineC + 4 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cpHigherWin = _checkpoint(ldC, 3, 255, 1, 2);
        game.supersedeClaim(certC, cpHigherWin, _cpSigs(cpHigherWin));
        (,,,,,,,,,,,, uint64 afterSupersedeEnd,,, uint8 cappedOutcome,) = game.matches(idCap);
        assertEq(afterSupersedeEnd, settleOpenC, "claimWindowEnd stays fixed at D + 8*W");
        assertEq(
            cappedOutcome, CertLib.HOMOG_BOTH_CORRECT, "Branch C WinAll supersede on late mirror capped to KeepStake"
        );
        assertTrue(game.lateMirrorClaim(idCap), "Branch C keeps lateMirrorClaim set");

        uint256 playerBefore = player.balance + game.withdrawable(player);
        uint256 poolFreeBeforeCap = game.poolFree();
        vm.warp(settleOpenC + 1);
        game.settleClaim(idCap);
        assertEq(player.balance + game.withdrawable(player), playerBefore + STAKE, "honest player recovers full stake");
        assertEq(game.poolFree(), poolFreeBeforeCap + STAKE, "tranche 100% released; 0 float drawn");

        // Case 3: Past timeoutOpensAt, even LoseAll openClaim reverts DeadlinePassed.
        vm.revertToState(baseSnap);
        bytes32 idExpired = keccak256("clock-skew-late-mirror-past-timeout");
        _fund(idExpired, false);
        _lock(idExpired, STAKE);
        CertLib.MatchLiveCert memory certE = _cert(idExpired, false, STAKE);
        bytes32 ldE = CertLib.matchLiveDigest(certE);
        (,,,,,,,,,,,,,,,, uint64 timeoutE) = game.matches(idExpired);
        assertEq(timeoutE, timeoutOpensAt);

        vm.warp(timeoutE + 1);
        CertLib.Checkpoint memory cpLateLose = _checkpoint(ldE, 1, 255, 255, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.openClaim(certE, cpLateLose, _liveSigs(certE), _cpSigs(cpLateLose));
    }

    /// Regression test for Cross-Chain Float-Pool Insolvency via Claim-Window Desync &
    /// Non-Equivocating Step Escalation:
    /// Colluding players co-sign non-equivocating `cp1` (P1 wins) and `cp3` (P2 wins)
    /// and try BOTH:
    /// (a) Opening `cp1` on Leg A at `D + 2*W`, trying to settle Leg A early while
    ///     escalating Leg B to `cp3` -> Leg A settlement stays locked until `D + 8*W`
    ///     and accepts watchtower's `WinAll -> LoseAll` `cp3` downgrade up to `D + 7*W`!
    /// (b) Waiting until `D + 6*W + 1` (past `_lateMirrorRebuttalDeadline = D + 6*W`)
    ///     after a late-mirror `cp1` (`LoseAll`) on Leg B to escalate to `cp3` (`KeepStake`)
    ///     -> REVERTED `DeadlinePassed`, preserving 100% stake reimbursement to the float pool!
    function test_colludingStepEscalation_cannotDesyncLegsOrDrainFloat() public {
        // Leg A (P1 = local), Leg B (P2 = local), and Leg L (P2 = local) share the exact same D and W.
        bytes32 idA = keccak256("collude-desync-leg-a");
        bytes32 idB = keccak256("collude-desync-leg-b");
        bytes32 idLate = keccak256("collude-late-mirror-b");
        _fund(idA, true);
        _lock(idA, STAKE);
        _fund(idB, false);
        _lock(idB, STAKE);
        _fund(idLate, false);
        _lock(idLate, STAKE);

        CertLib.MatchLiveCert memory certA = _cert(idA, true, STAKE);
        CertLib.MatchLiveCert memory certB = _cert(idB, false, STAKE);
        CertLib.MatchLiveCert memory certL = _cert(idLate, false, STAKE);
        bytes32 ldA = CertLib.matchLiveDigest(certA);
        bytes32 ldB = CertLib.matchLiveDigest(certB);
        bytes32 ldL = CertLib.matchLiveDigest(certL);
        (,,,,,,,,,, uint64 matchDeadline,, uint64 settleOpenA,,,,) = game.matches(idA);
        (,,,,,,,,,,,, uint64 settleOpenB,,,,) = game.matches(idB);
        assertEq(settleOpenA, settleOpenB, "both legs share exact fixed D + 8*W boundary");

        // Attack (a): Leg A opens cp1 (P1 wins) at D + 2*W.
        vm.warp(matchDeadline + 2 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp1A = _checkpoint(ldA, 1, 255, 255, 1); // TIMEOUT_P1_WINS = WinAll for A
        game.openClaim(certA, cp1A, _liveSigs(certA), _cpSigs(cp1A));

        // Open late-mirror cp1 (LoseAll for P2) on Leg L inside its HIGH-01 step-1 late-mirror window (D + 2*W + 5 <= D + 3*W).
        vm.warp(matchDeadline + 2 * CLAIM_WINDOW + 5);
        CertLib.Checkpoint memory cp1LateLose = _checkpoint(ldL, 1, 255, 255, 1); // LoseAll for P2
        game.openClaim(certL, cp1LateLose, _liveSigs(certL), _cpSigs(cp1LateLose));
        assertTrue(game.lateMirrorClaim(idLate));

        // Colluder B escalates to cp3 (P2 wins) on Leg B at D + 4*W (latest legal WinAll for step 3).
        vm.warp(matchDeadline + 4 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3B = _checkpoint(ldB, 3, 255, 1, 2); // TIMEOUT_P2_WINS = WinAll for B
        game.openClaim(certB, cp3B, _liveSigs(certB), _cpSigs(cp3B));

        // Attack (b): On the late-mirrored leg, a colluder CANNOT escalate LoseAll -> KeepStake
        // once `_lateMirrorRebuttalDeadline = D + 6*W` has passed (leaving `[D + 6*W, D + 7*W]`
        // for any rebuttal revealed <= D + 6*W to downgrade Leg A before D + 7*W).
        vm.warp(matchDeadline + 6 * CLAIM_WINDOW + 1); // strictly past late-mirror rebuttal deadline (`D + 6*W`)
        CertLib.Checkpoint memory cp3LateKeep = _checkpoint(ldL, 3, 255, 1, 2);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certL, cp3LateKeep, _cpSigs(cp3LateKeep));

        // Colluder A CANNOT settle Leg A early at D + 6*W + 1 or D + 7*W!
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(idA);

        // Watchtower mirrors cp3 (WinAll -> LoseAll downgrade for A!) onto Leg A up to D + 7*W!
        vm.warp(matchDeadline + 7 * CLAIM_WINDOW);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(idA);
        CertLib.Checkpoint memory cp3A = _checkpoint(ldA, 3, 255, 1, 2); // TIMEOUT_P2_WINS = LoseAll for A
        game.supersedeClaim(certA, cp3A, _cpSigs(cp3A));
    }

    /// Locking a tranche MUST reject `claimWindowSecs <= 2 * skewMarginSecs` so
    /// dispute close (`D + 6*W`) and settlement open (`D + 7*W`) are always
    /// separated by strictly more than `2 * skewMarginSecs`.
    function test_lockTranche_rejectsClaimWindowNotExceedingTwoSkew() public {
        bytes32 id = keccak256("bad-window-vs-skew");
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        cert.claimWindowSecs = 2 * SKEW; // exactly 2*S -> rejected
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    /// CRIT-1 regression:
    /// 1) Dual equivocation blocks immediate pre-window settleClaim() (must wait for claimWindowEnd),
    ///    and blocks WinAll/KeepStake settle(), while LoseAll 3-of-3 OutcomeCert STILL overrides localEquivocated.
    /// 2) WinAll 3-of-3 OutcomeCert settle() is gated to `<= disputeCloseDeadline (D + 6*W)`,
    ///    while LoseAll remains accepted past `D + 6*W` to protect float solvency.
    /// 3) Equivocation proofs with stepCount > TERMINAL_STEP_COUNT (4) revert BadOutcome.
    function test_CRIT1_dualEquivocationImmediateSettleGuard_settleDeadlines_andStepBounds() public {
        uint256 baseSnap = vm.snapshotState();

        // (1) Dual equivocation: immediate settleClaim blocked; LoseAll OutcomeCert still settles.
        bytes32 idDual = keccak256("crit1-dual-eq");
        _fund(idDual, true);
        _lock(idDual, STAKE);
        CertLib.MatchLiveCert memory certDual = _cert(idDual, true, STAKE);
        bytes32 ldDual = CertLib.matchLiveDigest(certDual);

        CertLib.Checkpoint memory lA = _checkpoint(ldDual, 2, 255, 255, 1);
        CertLib.Checkpoint memory lB = _checkpoint(ldDual, 2, 255, 255, 2);
        game.proveLocalEquivocation(
            idDual,
            lA,
            lB,
            _sign(localSessionPk, CertLib.checkpointDigest(lA)),
            _sign(localSessionPk, CertLib.checkpointDigest(lB))
        );
        game.submitEquivocationProof(
            certDual,
            lA,
            lB,
            _sign(counterSessionPk, CertLib.checkpointDigest(lA)),
            _sign(counterSessionPk, CertLib.checkpointDigest(lB))
        );

        // Before claimWindowEnd: settleClaim MUST revert DeadlineNotReached because counterEquivocated == true.
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(idDual);

        // WinAll & KeepStake OutcomeCert revert InvalidStatus when localEquivocated == true.
        CertLib.OutcomeCert memory ocWin = _outcome(idDual, ldDual, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.settle(certDual, ocWin, _liveSigs(certDual), _ocSigs(ocWin));

        CertLib.OutcomeCert memory ocKeep = _outcome(idDual, ldDual, CertLib.HOMOG_BOTH_CORRECT);
        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.settle(certDual, ocKeep, _liveSigs(certDual), _ocSigs(ocKeep));

        // LoseAll OutcomeCert STILL succeeds even with localEquivocated == true!
        uint256 poolBefore = game.poolFree();
        CertLib.OutcomeCert memory ocLose = _outcome(idDual, ldDual, CertLib.HETERO_P2_WINS);
        game.settle(certDual, ocLose, _liveSigs(certDual), _ocSigs(ocLose));
        assertEq(uint8(_status(idDual)), uint8(CrossChainGame.Status.Settled));
        assertEq(game.poolFree(), poolBefore + 2 * STAKE, "LoseAll reimburses pool on localEquivocated leg");

        // (2) WinAll settle() gated to D + 6*W (Conjecture-1 Bug #1 fix); LoseAll still allowed at D + 6*W + 1 and D + 7*W + 1.
        vm.revertToState(baseSnap);
        bytes32 idWinBoundary = keccak256("crit1-win-at-rebuttal-close");
        bytes32 idWinLate = keccak256("crit1-win-past-rebuttal-close");
        _fund(idWinBoundary, true);
        _lock(idWinBoundary, STAKE);
        _fund(idWinLate, true);
        _lock(idWinLate, STAKE);

        CertLib.MatchLiveCert memory certB = _cert(idWinBoundary, true, STAKE);
        CertLib.MatchLiveCert memory certL = _cert(idWinLate, true, STAKE);
        (,,,,,,,,,, uint64 matchDeadline,,,,,,) = game.matches(idWinBoundary);

        vm.warp(matchDeadline + 6 * CLAIM_WINDOW);
        CertLib.OutcomeCert memory ocWinOk =
            _outcome(idWinBoundary, CertLib.matchLiveDigest(certB), CertLib.HETERO_P1_WINS);
        game.settle(certB, ocWinOk, _liveSigs(certB), _ocSigs(ocWinOk));
        assertEq(uint8(_status(idWinBoundary)), uint8(CrossChainGame.Status.Settled));

        vm.warp(matchDeadline + 6 * CLAIM_WINDOW + 1);
        CertLib.OutcomeCert memory ocWinLate =
            _outcome(idWinLate, CertLib.matchLiveDigest(certL), CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(certL, ocWinLate, _liveSigs(certL), _ocSigs(ocWinLate));

        // LoseAll at D + 7*W + 1 still succeeds!
        CertLib.OutcomeCert memory ocLoseLate =
            _outcome(idWinLate, CertLib.matchLiveDigest(certL), CertLib.HETERO_P2_WINS);
        game.settle(certL, ocLoseLate, _liveSigs(certL), _ocSigs(ocLoseLate));
        assertEq(uint8(_status(idWinLate)), uint8(CrossChainGame.Status.Settled));

        // (3) Equivocation proofs with stepCount > TERMINAL_STEP_COUNT (4) revert BadOutcome.
        vm.revertToState(baseSnap);
        bytes32 idStep = keccak256("crit1-eq-step-bounds");
        _fund(idStep, true);
        _lock(idStep, STAKE);
        CertLib.MatchLiveCert memory certS = _cert(idStep, true, STAKE);
        bytes32 ldS = CertLib.matchLiveDigest(certS);
        CertLib.Checkpoint memory badA = _checkpoint(ldS, 5, 255, 255, 1);
        CertLib.Checkpoint memory badB = _checkpoint(ldS, 5, 255, 255, 2);

        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.submitEquivocationProof(
            certS,
            badA,
            badB,
            _sign(counterSessionPk, CertLib.checkpointDigest(badA)),
            _sign(counterSessionPk, CertLib.checkpointDigest(badB))
        );
        vm.expectRevert(CrossChainGame.BadOutcome.selector);
        game.proveLocalEquivocation(
            idStep,
            badA,
            badB,
            _sign(localSessionPk, CertLib.checkpointDigest(badA)),
            _sign(localSessionPk, CertLib.checkpointDigest(badB))
        );
    }

    /// CRIT-2 & LOW-03 regression:
    /// 1) lockTranche rejects quoteValidUntil > fundDeadline, block.timestamp + 2*SKEW > fundDeadline,
    ///    block.timestamp > fundDeadline, block.timestamp >= matchDeadline, and aIsP1 > 1.
    /// 2) refundNoCert reverts up to fundDeadline + 2*SKEW and succeeds at +1.
    function test_CRIT2_lockTrancheAndRefundNoCertRespectFundDeadlineAndTwoSkewGap() public {
        uint64 nowTs = uint64(block.timestamp);
        uint64 fundDeadline = nowTs + 3600;
        uint64 matchDeadline = nowTs + 7200;

        // (1) aIsP1 > 1 rejected with CertMismatch.
        bytes32 idBadRole = keccak256("crit2-bad-a-is-p1");
        _fundWithDeadlines(idBadRole, true, fundDeadline, matchDeadline);
        CertLib.MatchLiveCert memory certBadRole = _certMd(idBadRole, true, STAKE, nowTs, matchDeadline);
        certBadRole.aIsP1 = 2;
        vm.expectRevert(CrossChainGame.CertMismatch.selector);
        game.lockTranche(certBadRole, _sign(operatorPk, CertLib.matchLiveDigest(certBadRole)));

        // (2) quoteValidUntil > fundDeadline rejected with DeadlinePassed.
        bytes32 idQuoteOver = keccak256("crit2-quote-past-fund");
        _fundWithDeadlines(idQuoteOver, true, fundDeadline, matchDeadline);
        CertLib.MatchLiveCert memory certQuoteOver = _certMd(idQuoteOver, true, STAKE, nowTs, matchDeadline);
        certQuoteOver.quoteMaxAgeSecs = 3601; // quoteTimestamp + 3601 > fundDeadline
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certQuoteOver, _sign(operatorPk, CertLib.matchLiveDigest(certQuoteOver)));

        // (3) block.timestamp + 2*SKEW > fundDeadline rejected with DeadlinePassed.
        bytes32 idSkew = keccak256("crit2-lock-too-close-to-fund");
        _fundWithDeadlines(idSkew, true, fundDeadline, matchDeadline);
        uint64 tooLateLockTs = fundDeadline - 2 * SKEW + 1;
        vm.warp(tooLateLockTs);
        CertLib.MatchLiveCert memory certSkew = _certMd(idSkew, true, STAKE, tooLateLockTs, matchDeadline);
        certSkew.quoteMaxAgeSecs = 60; // quoteValidUntil <= fundDeadline, but now + 2*SKEW > fundDeadline
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certSkew, _sign(operatorPk, CertLib.matchLiveDigest(certSkew)));

        // (4) refundNoCert reverts at fundDeadline + 2*SKEW and succeeds at +1.
        vm.warp(fundDeadline + 2 * SKEW);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundNoCert(idSkew);

        vm.warp(fundDeadline + 2 * SKEW + 1);
        game.refundNoCert(idSkew);
        assertEq(uint8(_status(idSkew)), uint8(CrossChainGame.Status.RefundedNoCert));
    }

    /// HIGH-01 regression:
    /// Late-mirror LoseAll openClaim is bounded to `min(D + (k + 2)*W, D + 6*W)`,
    /// never stretching all the way to `timeoutOpensAt`.
    function test_HIGH01_lateMirrorOpenClaimCappedAtStepPlusTwoAndDisputeClose() public {
        uint256 baseSnap = vm.snapshotState();

        // Step 1 late-mirror closes at D + 3*W: succeeds at D + 3*W, reverts at D + 3*W + 1.
        bytes32 idS1Ok = keccak256("high01-step1-ok");
        bytes32 idS1Late = keccak256("high01-step1-late");
        _fund(idS1Ok, false);
        _lock(idS1Ok, STAKE);
        _fund(idS1Late, false);
        _lock(idS1Late, STAKE);
        CertLib.MatchLiveCert memory certS1Ok = _cert(idS1Ok, false, STAKE);
        CertLib.MatchLiveCert memory certS1Late = _cert(idS1Late, false, STAKE);
        (,,,,,,,,,, uint64 matchDeadline,,,,,,) = game.matches(idS1Ok);

        vm.warp(matchDeadline + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp1Ok = _checkpoint(CertLib.matchLiveDigest(certS1Ok), 1, 255, 255, 1);
        game.openClaim(certS1Ok, cp1Ok, _liveSigs(certS1Ok), _cpSigs(cp1Ok));
        assertTrue(game.lateMirrorClaim(idS1Ok));

        vm.warp(matchDeadline + 3 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp1Late = _checkpoint(CertLib.matchLiveDigest(certS1Late), 1, 255, 255, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.openClaim(certS1Late, cp1Late, _liveSigs(certS1Late), _cpSigs(cp1Late));

        // Step 4 late-mirror caps at D + 6*W (disputeCloseDeadline): succeeds at D + 6*W, reverts at D + 6*W + 1.
        vm.revertToState(baseSnap);
        bytes32 idS4Ok = keccak256("high01-step4-ok");
        bytes32 idS4Late = keccak256("high01-step4-late");
        _fund(idS4Ok, false);
        _lock(idS4Ok, STAKE);
        _fund(idS4Late, false);
        _lock(idS4Late, STAKE);
        CertLib.MatchLiveCert memory certS4Ok = _cert(idS4Ok, false, STAKE);
        CertLib.MatchLiveCert memory certS4Late = _cert(idS4Late, false, STAKE);
        (,,,,,,,,,, uint64 md4,,,,,,) = game.matches(idS4Ok);

        vm.warp(md4 + 6 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp4Ok = _checkpoint(CertLib.matchLiveDigest(certS4Ok), 4, 1, 0, 1);
        game.openClaim(certS4Ok, cp4Ok, _liveSigs(certS4Ok), _cpSigs(cp4Ok));
        assertTrue(game.lateMirrorClaim(idS4Ok));

        vm.warp(md4 + 6 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4Late = _checkpoint(CertLib.matchLiveDigest(certS4Late), 4, 1, 0, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.openClaim(certS4Late, cp4Late, _liveSigs(certS4Late), _cpSigs(cp4Late));
    }

    /// W2-CRIT-1 (E1-1 / E1-3 / F2-1 / F2-2 / F3-1 / F-02) regression:
    /// Split lock window gives the dedicated `lockOperator` / `owner` watchtower
    /// an exclusive mirror-lock grace window `(fundDeadline - 2*S, fundDeadline]`
    /// (even past `quoteValidUntil`), while non-operators (including `operatorSigner`)
    /// are cut off at `fundDeadline - 2*S` and `refundNoCert` remains gated strictly
    /// after `fundDeadline + 2*S`.
    function test_W2_CRIT1_splitLockWindow_operatorGraceAndRefundParity() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);

        uint64 nowTs = uint64(block.timestamp);
        uint64 fundDeadline = nowTs + CLAIM_WINDOW + 900;
        uint64 matchDeadline = fundDeadline + 3600;

        // (a) Non-operator (including operatorSigner) rejected inside (fundDeadline - W, fundDeadline]
        //     (Conjecture-1 Bug #2 fix), accepted at exact boundary `fundDeadline - W`.
        bytes32 idNonOp = keccak256("w2-crit1-non-op");
        _fundWithDeadlines(idNonOp, true, fundDeadline, matchDeadline);

        vm.warp(fundDeadline - CLAIM_WINDOW + 1);
        CertLib.MatchLiveCert memory certLateNonOp =
            _certMd(idNonOp, true, STAKE, fundDeadline - CLAIM_WINDOW + 1, matchDeadline);
        certLateNonOp.quoteMaxAgeSecs = 60;
        vm.prank(player);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certLateNonOp, _sign(operatorPk, CertLib.matchLiveDigest(certLateNonOp)));

        vm.prank(operatorSigner);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certLateNonOp, _sign(operatorPk, CertLib.matchLiveDigest(certLateNonOp)));

        // Non-operator succeeds at exact `fundDeadline - W` with fresh quote <= fundDeadline.
        bytes32 idNonOpBoundary = keccak256("w2-crit1-non-op-boundary");
        vm.warp(nowTs);
        _fundWithDeadlines(idNonOpBoundary, true, fundDeadline, matchDeadline);
        vm.warp(fundDeadline - CLAIM_WINDOW);
        CertLib.MatchLiveCert memory certBoundary =
            _certMd(idNonOpBoundary, true, STAKE, fundDeadline - CLAIM_WINDOW, matchDeadline);
        certBoundary.quoteMaxAgeSecs = 60;
        vm.prank(makeAddr("thirdPartyCranker"));
        game.lockTranche(certBoundary, _sign(operatorPk, CertLib.matchLiveDigest(certBoundary)));
        assertEq(uint8(_status(idNonOpBoundary)), uint8(CrossChainGame.Status.Locked));

        // (b) Dedicated `lockOperator` succeeds inside (fundDeadline - W, fundDeadline]
        //     EVEN AFTER `quoteValidUntil` has expired, AND `settle()` succeeds afterward!
        bytes32 idOpGrace = keccak256("w2-crit1-op-grace");
        vm.warp(nowTs);
        _fundWithDeadlines(idOpGrace, true, fundDeadline, matchDeadline);
        CertLib.MatchLiveCert memory certExpiredQuote = _certMd(idOpGrace, true, STAKE, nowTs, matchDeadline);
        certExpiredQuote.quoteMaxAgeSecs = 60; // quoteValidUntil = nowTs + 60 << fundDeadline
        bytes memory opSig = _sign(operatorPk, CertLib.matchLiveDigest(certExpiredQuote));

        vm.warp(fundDeadline); // exact fundDeadline, well past quoteValidUntil and fundDeadline - W
        vm.prank(lockOp);
        game.lockTranche(certExpiredQuote, opSig);
        assertEq(uint8(_status(idOpGrace)), uint8(CrossChainGame.Status.Locked));

        // Subsequent settle() on that operator-mirror-locked match MUST succeed (not revert StaleQuote).
        bytes32 liveDigest = CertLib.matchLiveDigest(certExpiredQuote);
        CertLib.OutcomeCert memory oc = _outcome(idOpGrace, liveDigest, CertLib.HETERO_P2_WINS);
        game.settle(certExpiredQuote, oc, _liveSigs(certExpiredQuote), _ocSigs(oc));
        assertEq(uint8(_status(idOpGrace)), uint8(CrossChainGame.Status.Settled));

        // Owner can also execute mirror-lock inside the exclusive grace window `(F - W, F]`, and openClaim() succeeds.
        bytes32 idOwnerGrace = keccak256("w2-crit1-owner-grace");
        vm.warp(nowTs);
        _fundWithDeadlines(idOwnerGrace, true, fundDeadline, matchDeadline);
        CertLib.MatchLiveCert memory certOwnerGrace = _certMd(idOwnerGrace, true, STAKE, nowTs, matchDeadline);
        certOwnerGrace.quoteMaxAgeSecs = 60;
        vm.warp(fundDeadline - CLAIM_WINDOW + 1);
        vm.prank(owner);
        game.lockTranche(certOwnerGrace, _sign(operatorPk, CertLib.matchLiveDigest(certOwnerGrace)));
        assertEq(uint8(_status(idOwnerGrace)), uint8(CrossChainGame.Status.Locked));
        CertLib.Checkpoint memory cp1 = _checkpoint(CertLib.matchLiveDigest(certOwnerGrace), 1, 255, 255, 1);
        game.openClaim(certOwnerGrace, cp1, _liveSigs(certOwnerGrace), _cpSigs(cp1));
        assertEq(uint8(_status(idOwnerGrace)), uint8(CrossChainGame.Status.Claiming));

        // (c) lockOperator rejected strictly after `fundDeadline`.
        bytes32 idOpAfter = keccak256("w2-crit1-op-after");
        vm.warp(nowTs);
        _fundWithDeadlines(idOpAfter, true, fundDeadline, matchDeadline);
        CertLib.MatchLiveCert memory certAfter = _certMd(idOpAfter, true, STAKE, nowTs, matchDeadline);
        vm.warp(fundDeadline + 1);
        vm.prank(lockOp);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certAfter, _sign(operatorPk, CertLib.matchLiveDigest(certAfter)));

        // (d) refundNoCert rejected up to `fundDeadline + 2*S`, succeeds at `+1`.
        vm.warp(fundDeadline + 2 * SKEW);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundNoCert(idOpAfter);

        vm.warp(fundDeadline + 2 * SKEW + 1);
        game.refundNoCert(idOpAfter);
        assertEq(uint8(_status(idOpAfter)), uint8(CrossChainGame.Status.RefundedNoCert));
    }

    /// F3-5: `_validateConfig` rejects `maxClaimWindowSecs <= 2 * skewMarginSecs`
    /// on both `initialize` and `setConfig` so `lockTranche` can never be silently bricked.
    function test_F3_5_validateConfig_rejectsMaxClaimWindowNotExceedingTwoSkew() public {
        // Equal to 2 * SKEW -> rejected in setConfig.
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2 * SKEW, SKEW);

        // Strictly less than 2 * SKEW -> rejected in setConfig.
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2 * SKEW - 1, SKEW);

        // Equal to 2 * SKEW -> rejected in initialize.
        bytes memory badInit = abi.encodeCall(
            CrossChainGame.initialize,
            (CHAIN_TAG, owner, operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2 * SKEW, SKEW)
        );
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        new ERC1967Proxy(address(impl), badInit);

        // 2 * SKEW + 1 -> accepted.
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2 * SKEW + 1, SKEW);
        assertEq(game.maxClaimWindowSecs(), 2 * SKEW + 1);
    }

    /// F3-7: `proveLocalEquivocation` rejects duplicate submission once recorded.
    function test_F3_7_proveLocalEquivocation_rejectsDuplicateSubmission() public {
        bytes32 id = keccak256("f3-7-local-eq-idem");
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cpA = _checkpoint(ld, 1, 255, 255, 1);
        CertLib.Checkpoint memory cpB = _checkpoint(ld, 1, 255, 255, 2);
        bytes memory sigA = _sign(localSessionPk, CertLib.checkpointDigest(cpA));
        bytes memory sigB = _sign(localSessionPk, CertLib.checkpointDigest(cpB));

        game.proveLocalEquivocation(id, cpA, cpB, sigA, sigB);
        assertTrue(game.localEquivocated(id));

        vm.expectRevert(CrossChainGame.InvalidStatus.selector);
        game.proveLocalEquivocation(id, cpA, cpB, sigA, sigB);
    }

    /// F-P0-02 (S02-P0-01 / F-02): Dedicated `lockOperator` / `owner` mirror-locks
    /// strictly inside `inExclusiveMirrorWindow` bypass pause, `dailyTrancheCapWei`,
    /// and `PoolInsufficient` (clamping `trancheWei` to `poolFree` and flagging
    /// `mirrorLockClamped`), while non-operators (including `operatorSigner`) AND
    /// any caller outside `inExclusiveMirrorWindow` remain strictly gated.
    function test_F_P0_02_operatorMirrorLock_exemptsPauseDailyCapAndClampsPoolFreeWithFullSolvency() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);

        // 1. Paused contract: outside exclusive mirror window even lockOp & owner revert EnforcedPause;
        //    inside exclusive mirror window non-op & operatorSigner revert EnforcedPause while lockOp & owner SUCCEED!
        {
            uint64 t0 = uint64(vm.getBlockTimestamp());
            uint64 fd0 = t0 + 1 days;
            uint64 md0 = t0 + 2 days;
            bytes32 idPausedOp = keccak256("f-p0-02-paused-op");
            bytes32 idPausedOwner = keccak256("f-p0-02-paused-owner");
            _fundWithDeadlines(idPausedOp, true, fd0, md0);
            _fundWithDeadlines(idPausedOwner, true, fd0, md0);
            CertLib.MatchLiveCert memory certPausedOp = _certMd(idPausedOp, true, STAKE, t0, md0);
            CertLib.MatchLiveCert memory certPausedOwner = _certMd(idPausedOwner, true, STAKE, t0, md0);

            vm.prank(owner);
            game.pause();

            // Outside exclusive mirror window: ALL callers revert EnforcedPause.
            vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
            game.lockTranche(certPausedOp, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOp)));

            vm.prank(lockOp);
            vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
            game.lockTranche(certPausedOp, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOp)));

            vm.prank(owner);
            vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
            game.lockTranche(certPausedOwner, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOwner)));

            // Warp into exclusive mirror window `(fd0 - 2*SKEW, fd0]`:
            // operatorSigner STILL reverts EnforcedPause; lockOp & owner SUCCEED!
            vm.warp(fd0 - SKEW);
            vm.prank(operatorSigner);
            vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
            game.lockTranche(certPausedOp, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOp)));

            vm.prank(lockOp);
            game.lockTranche(certPausedOp, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOp)));
            assertEq(uint8(_status(idPausedOp)), uint8(CrossChainGame.Status.Locked));

            vm.prank(owner);
            game.lockTranche(certPausedOwner, _sign(operatorPk, CertLib.matchLiveDigest(certPausedOwner)));
            assertEq(uint8(_status(idPausedOwner)), uint8(CrossChainGame.Status.Locked));

            vm.prank(owner);
            game.unpause();
        }

        // 2. Daily tranche cap exhausted (step 1 already locked 2*STAKE == MAX_TRANCHE):
        //    outside exclusive mirror window non-op AND lockOp revert DailyTrancheCapExceeded;
        //    inside exclusive mirror window lockOp SUCCEEDS and updates trancheLockedInWindow!
        {
            vm.prank(owner);
            game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, MAX_TRANCHE, CLAIM_WINDOW, SKEW);

            uint64 t1 = uint64(vm.getBlockTimestamp());
            uint64 fd1 = t1 + 3600; // < 1 day so we stay in the same 24h daily cap window
            uint64 md1 = t1 + 7200;
            bytes32 idOverCap = keccak256("f-p0-02-over-cap");
            _fundWithDeadlines(idOverCap, true, fd1, md1);

            CertLib.MatchLiveCert memory certOverCap = _certMd(idOverCap, true, STAKE, t1, md1);
            vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
            game.lockTranche(certOverCap, _sign(operatorPk, CertLib.matchLiveDigest(certOverCap)));

            vm.prank(lockOp);
            vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
            game.lockTranche(certOverCap, _sign(operatorPk, CertLib.matchLiveDigest(certOverCap)));

            vm.warp(fd1 - SKEW);
            vm.prank(lockOp);
            game.lockTranche(certOverCap, _sign(operatorPk, CertLib.matchLiveDigest(certOverCap)));
            assertEq(uint8(_status(idOverCap)), uint8(CrossChainGame.Status.Locked));
            assertFalse(game.mirrorLockClamped(idOverCap), "ample poolFree -> not clamped");
            assertEq(game.trancheLockedInWindow(), 3 * STAKE, "operator mirror-lock still accounts into window");
        }

        // 3. PoolInsufficient: drain poolFree below STAKE (to STAKE / 2).
        //    Non-operator reverts PoolInsufficient; lockOp clamps trancheWei to STAKE / 2,
        //    sets mirrorLockClamped, conserves poolFree + poolLocked, and settles LoseAll cleanly!
        uint128 partialFree = STAKE / 2;
        uint256 withdrawAmt = game.poolFree() - partialFree;
        vm.prank(owner);
        game.poolWithdraw(withdrawAmt);
        assertEq(game.poolFree(), partialFree);

        // Restore generous daily cap so non-operator specifically hits PoolInsufficient.
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);

        uint64 t2 = uint64(vm.getBlockTimestamp());
        uint64 fd2 = t2 + 1 days;
        uint64 md2 = t2 + 2 days;
        bytes32 idClamped = keccak256("f-p0-02-clamped-partial");
        bytes32 idClampedZero = keccak256("f-p0-02-clamped-zero");
        _fundWithDeadlines(idClamped, true, fd2, md2);
        _fundWithDeadlines(idClampedZero, true, fd2, md2);
        CertLib.MatchLiveCert memory certClamped = _certMd(idClamped, true, STAKE, t2, md2);
        CertLib.MatchLiveCert memory certClampedZero = _certMd(idClampedZero, true, STAKE, t2, md2);

        vm.expectRevert(CrossChainGame.PoolInsufficient.selector);
        game.lockTranche(certClamped, _sign(operatorPk, CertLib.matchLiveDigest(certClamped)));

        // P0-06: Outside the exclusive mirror window (now <= fundDeadline - 2*SKEW),
        // even lockOp MUST NOT clamp trancheWei (reverts PoolInsufficient).
        vm.prank(lockOp);
        vm.expectRevert(CrossChainGame.PoolInsufficient.selector);
        game.lockTranche(certClamped, _sign(operatorPk, CertLib.matchLiveDigest(certClamped)));

        // Warp into the exclusive mirror window (fundDeadline - 2*SKEW, fundDeadline].
        vm.warp(fd2 - SKEW);

        uint256 totalPoolBefore = game.poolFree() + game.poolLocked();
        vm.expectEmit(true, false, false, true, address(game));
        emit CrossChainGame.MirrorLockClamped(idClamped, STAKE, partialFree);
        vm.prank(lockOp);
        game.lockTranche(certClamped, _sign(operatorPk, CertLib.matchLiveDigest(certClamped)));
        assertEq(uint8(_status(idClamped)), uint8(CrossChainGame.Status.Locked));
        assertTrue(game.mirrorLockClamped(idClamped), "clamped flag set");
        assertEq(game.matchShortfallWei(idClamped), STAKE - partialFree, "shortfall recorded");
        (,,,,,,,, uint128 recordedTranche,,,,,,,,) = game.matches(idClamped);
        assertEq(recordedTranche, partialFree, "trancheWei clamped to available poolFree");
        assertEq(game.poolFree(), 0);
        assertEq(game.poolFree() + game.poolLocked(), totalPoolBefore, "pool total strictly conserved");

        // Even with poolFree == 0, lockOp mirror-lock in exclusive window succeeds with trancheWei == 0.
        vm.expectEmit(true, false, false, true, address(game));
        emit CrossChainGame.MirrorLockClamped(idClampedZero, STAKE, 0);
        vm.prank(lockOp);
        game.lockTranche(certClampedZero, _sign(operatorPk, CertLib.matchLiveDigest(certClampedZero)));
        assertEq(uint8(_status(idClampedZero)), uint8(CrossChainGame.Status.Locked));
        assertTrue(game.mirrorLockClamped(idClampedZero));
        assertEq(game.matchShortfallWei(idClampedZero), STAKE);
        (,,,,,,,, uint128 zeroTranche,,,,,,,,) = game.matches(idClampedZero);
        assertEq(zeroTranche, 0);

        // Settling LoseAll (P2 wins when local is P1) on the clamped match clears pending shortfall
        // and reimburses pool cleanly!
        CertLib.OutcomeCert memory ocLose =
            _outcome(idClamped, CertLib.matchLiveDigest(certClamped), CertLib.HETERO_P2_WINS);
        game.settle(certClamped, ocLose, _liveSigs(certClamped), _ocSigs(ocLose));
        assertEq(uint8(_status(idClamped)), uint8(CrossChainGame.Status.Settled));
        assertEq(game.matchShortfallWei(idClamped), 0, "LoseAll clears pending shortfall");
        assertEq(game.totalShortfallWei(), 0, "no player shortfall realized on LoseAll");
        assertEq(game.poolFree(), partialFree + STAKE, "pool recovered clamped tranche + loser stake");

        // Settling WinAll on idClampedZero (where trancheWei == 0, shortfall == STAKE) records
        // player shortfall and blocks poolWithdraw until fully reimbursed via claimShortfall!
        CertLib.OutcomeCert memory ocWin =
            _outcome(idClampedZero, CertLib.matchLiveDigest(certClampedZero), CertLib.HETERO_P1_WINS);
        game.settle(certClampedZero, ocWin, _liveSigs(certClampedZero), _ocSigs(ocWin));
        assertEq(game.shortfallOwed(player), STAKE, "winner shortfall tracked on-chain");
        assertEq(game.totalShortfallWei(), STAKE, "totalShortfallWei tracks aggregate owed");

        // Operator CANNOT withdraw from poolFree while totalShortfallWei > 0!
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.ShortfallOutstanding.selector);
        game.poolWithdraw(1);

        // Permissionless claimShortfall pays player exact STAKE from poolFree and unlocks poolWithdraw.
        uint256 playerBalBefore = player.balance;
        game.claimShortfall(player);
        assertEq(player.balance - playerBalBefore, STAKE, "winner reimbursed exact shortfall");
        assertEq(game.shortfallOwed(player), 0);
        assertEq(game.totalShortfallWei(), 0);

        vm.prank(owner);
        game.poolWithdraw(1);
    }

    function test_P1_06_poolDepositRestrictedToOwnerOrOperator() public {
        vm.deal(player, 1 ether);
        vm.prank(player);
        vm.expectRevert(CrossChainGame.UnauthorizedPoolFunder.selector);
        game.poolDeposit{value: 0.1 ether}();

        uint256 before = game.poolFree();
        vm.deal(operatorSigner, 1 ether);
        vm.prank(operatorSigner);
        game.poolDeposit{value: 0.1 ether}();
        assertEq(game.poolFree(), before + 0.1 ether, "operatorSigner may fund pool");

        vm.prank(owner);
        game.poolDeposit{value: 0.2 ether}();
        assertEq(game.poolFree(), before + 0.3 ether, "owner may fund pool");
    }

    function test_P1_06_skewMarginSecsSnapshottedAtFundProtectsRefundNoCert() public {
        bytes32 id = keccak256("p1-06-skew-snapshot");
        _fund(id, true);
        (,,,,,,,,, uint64 fundDeadline,,,,,,,) = game.matches(id);
        assertEq(game.matchSkewMarginSecs(id), SKEW, "skew snapshotted at createMatch");

        // Owner doubles live skewMarginSecs after match is funded.
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 5 * SKEW, 2 * SKEW);

        // Still blocked at fundDeadline + 2*SKEW (snapshotted), succeeds at +1 (unaffected by live 2*SKEW!).
        vm.warp(uint256(fundDeadline) + 2 * uint256(SKEW));
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.refundNoCert(id);

        vm.warp(uint256(fundDeadline) + 2 * uint256(SKEW) + 1);
        game.refundNoCert(id);
        assertEq(uint8(_status(id)), uint8(CrossChainGame.Status.RefundedNoCert));
    }

    function test_P2_06_chainTaggedUpgradeableValidatesBlockChainId() public {
        // block.chainid is 84532 in setUp; wrong chainTag MUST revert BadChainTag.
        bytes memory badChainInit = abi.encodeCall(
            CrossChainGame.initialize,
            (
                keccak256("eip155:1"),
                owner,
                operatorSigner,
                treasury,
                SPLIT_BPS,
                STAKE,
                MAX_TRANCHE,
                DAILY_CAP,
                CLAIM_WINDOW,
                SKEW
            )
        );
        vm.expectRevert(abi.encodeWithSignature("BadChainTag()"));
        new ERC1967Proxy(address(impl), badChainInit);
    }

    // --- Pillar 6A regressions: CHAIN-1, CHAIN-3, CHAIN-4 ----------------

    /// CHAIN-1 (CRITICAL): Past `D + 7*W`, EVERY non-`LoseAll` `settle()` outcome
    /// (`WinAll`, `KeepStake`, `HalfBack`, `ForfeitToTreasury`) MUST revert
    /// `DeadlinePassed` (including when overriding `Claiming(LoseAll)`), while
    /// local `LoseAll` remains accepted past `D + 7*W` and `D + 8*W` to reimburse
    /// the operator float pool.
    function test_CHAIN1_settlePastDisputeCloseRevertsAllNonLoseAllOutcomes_AllowsLoseAll() public {
        uint256 baseSnap = vm.snapshotState();

        // 1. All 4 non-LoseAll outcomes (WinAll, KeepStake, HalfBack, ForfeitToTreasury)
        //    revert DeadlinePassed at D + 7*W + 1 on a Claiming(LoseAll) leg, while
        //    local LoseAll succeeds.
        bytes32 idClaim = keccak256("chain1-claiming-loseall");
        _fund(idClaim, true); // local player is P1
        _lock(idClaim, STAKE);
        CertLib.MatchLiveCert memory certC = _cert(idClaim, true, STAKE);
        bytes32 ldC = CertLib.matchLiveDigest(certC);
        (,,,,,,,,,, uint64 matchDeadline,, uint64 settleOpen,,,,) = game.matches(idClaim);

        // Open a LoseAll claim (step 1: P2 first committer => TIMEOUT_P2_WINS = LoseAll for P1).
        CertLib.Checkpoint memory cpLose = _checkpoint(ldC, 1, 255, 255, 2);
        game.openClaim(certC, cpLose, _liveSigs(certC), _cpSigs(cpLose));
        assertEq(uint8(_status(idClaim)), uint8(CrossChainGame.Status.Claiming));

        // Warp to D + 6*W + 1 (1 second past rebuttalCloseDeadline, Conjecture-1 Bug #1 fix).
        vm.warp(matchDeadline + 6 * CLAIM_WINDOW + 1);

        uint8[5] memory blockedKinds = [
            CertLib.HETERO_P1_WINS, // WinAll
            CertLib.HOMOG_BOTH_CORRECT, // KeepStake
            CertLib.HOMOG_P1_CORRECT, // HalfBack
            CertLib.BOTH_WRONG, // ForfeitToTreasury
            CertLib.TIMEOUT_BOTH_FORFEIT // ForfeitToTreasury (timeout)
        ];
        for (uint256 i = 0; i < blockedKinds.length; i++) {
            CertLib.OutcomeCert memory oc = _outcome(idClaim, ldC, blockedKinds[i]);
            vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
            game.settle(certC, oc, _liveSigs(certC), _ocSigs(oc));
        }
        assertEq(uint8(_status(idClaim)), uint8(CrossChainGame.Status.Claiming), "Claiming(LoseAll) preserved");

        // At D + 7*W (exact old Bug #1B window), HomogBothCorrect override of Claiming(LoseAll) MUST revert!
        vm.warp(matchDeadline + 7 * CLAIM_WINDOW);
        CertLib.OutcomeCert memory ocBug1B = _outcome(idClaim, ldC, CertLib.HOMOG_BOTH_CORRECT);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(certC, ocBug1B, _liveSigs(certC), _ocSigs(ocBug1B));

        // Even past D + 8*W, KeepStake/HalfBack/ForfeitToTreasury still revert, while settleClaim reimburses float!
        vm.warp(settleOpen + 1);
        CertLib.OutcomeCert memory ocLateKeep = _outcome(idClaim, ldC, CertLib.HOMOG_BOTH_CORRECT);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(certC, ocLateKeep, _liveSigs(certC), _ocSigs(ocLateKeep));

        uint256 poolBeforeClaim = game.poolFree();
        game.settleClaim(idClaim);
        assertEq(uint8(_status(idClaim)), uint8(CrossChainGame.Status.ClaimSettled));
        assertEq(game.poolFree(), poolBeforeClaim + 2 * STAKE, "Claiming(LoseAll) reimbursed 100% of stake to pool");

        // 2. Local LoseAll settle() STILL succeeds past D + 7*W and past D + 8*W on a Locked leg.
        vm.revertToState(baseSnap);
        bytes32 idLoseLate = keccak256("chain1-loseall-past-8w");
        _fund(idLoseLate, true);
        _lock(idLoseLate, STAKE);
        CertLib.MatchLiveCert memory certL = _cert(idLoseLate, true, STAKE);
        bytes32 ldL = CertLib.matchLiveDigest(certL);
        (,,,,,,,,,, uint64 mdL,,,,,,) = game.matches(idLoseLate);

        vm.warp(mdL + 8 * CLAIM_WINDOW + 10);
        uint256 poolBeforeLose = game.poolFree();
        CertLib.OutcomeCert memory ocLose = _outcome(idLoseLate, ldL, CertLib.HETERO_P2_WINS);
        game.settle(certL, ocLose, _liveSigs(certL), _ocSigs(ocLose));
        assertEq(uint8(_status(idLoseLate)), uint8(CrossChainGame.Status.Settled));
        assertEq(game.poolFree(), poolBeforeLose + 2 * STAKE, "late LoseAll settle reimburses float");

        // 3. Exact boundary D + 6*W still accepts KeepStake, HalfBack, and ForfeitToTreasury
        //    (Conjecture-1 Bug #1 fix; D + 6*W + 1 through D + 7*W revert).
        uint8[3] memory boundaryKinds = [CertLib.HOMOG_BOTH_CORRECT, CertLib.HOMOG_P1_CORRECT, CertLib.BOTH_WRONG];
        for (uint256 i = 0; i < boundaryKinds.length; i++) {
            vm.revertToState(baseSnap);
            bytes32 idB = keccak256(abi.encode("chain1-boundary", i));
            _fund(idB, true);
            _lock(idB, STAKE);
            CertLib.MatchLiveCert memory certB = _cert(idB, true, STAKE);
            bytes32 ldB = CertLib.matchLiveDigest(certB);
            (,,,,,,,,,, uint64 mdB,,,,,,) = game.matches(idB);
            vm.warp(mdB + 6 * CLAIM_WINDOW);
            CertLib.OutcomeCert memory ocB = _outcome(idB, ldB, boundaryKinds[i]);
            game.settle(certB, ocB, _liveSigs(certB), _ocSigs(ocB));
            assertEq(uint8(_status(idB)), uint8(CrossChainGame.Status.Settled), "exact D+6*W accepted");
        }
    }

    /// @notice Conjecture-1 regression tests: verifies Exploits 1A, 1B, 2A, and
    ///         pre-pause bogus-`claimWindowSecs` bypass are all blocked on-chain.
    function test_Conjecture1_Bug1_and_Bug2_exploitRegressions() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);

        // Bug #1A: At t = D + 7*W, non-LoseAll settle(HomogBothCorrect) MUST revert on Locked leg.
        bytes32 id1a = keccak256("conj1-bug1a");
        _fund(id1a, false);
        _lock(id1a, STAKE);
        CertLib.MatchLiveCert memory cert1a = _cert(id1a, false, STAKE);
        bytes32 ld1a = CertLib.matchLiveDigest(cert1a);
        (,,,,,,,,,, uint64 md1a,,,,,,) = game.matches(id1a);
        vm.warp(md1a + 7 * CLAIM_WINDOW);
        CertLib.OutcomeCert memory ocKeep1a = _outcome(id1a, ld1a, CertLib.HOMOG_BOTH_CORRECT);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(cert1a, ocKeep1a, _liveSigs(cert1a), _ocSigs(ocKeep1a));

        // Bug #1B: On a Claiming(LoseAll) leg (late-mirror cp1 opened at D + 2*W + 1),
        // non-LoseAll settle(HomogBothCorrect) MUST revert at D + 6*W + 1 and D + 7*W,
        // while still succeeding at exact rebuttal close D + 6*W.
        uint64 t1b = uint64(vm.getBlockTimestamp());
        uint64 fd1b = t1b + CLAIM_WINDOW + 900;
        uint64 md1b = fd1b + 3600;
        bytes32 id1b = keccak256("conj1-bug1b");
        _fundWithDeadlines(id1b, false, fd1b, md1b);
        CertLib.MatchLiveCert memory cert1b = _certMd(id1b, false, STAKE, t1b, md1b);
        bytes32 ld1b = CertLib.matchLiveDigest(cert1b);
        game.lockTranche(cert1b, _sign(operatorPk, ld1b));
        vm.warp(md1b + 2 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp1Lose1b = _checkpoint(ld1b, 1, 255, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        game.openClaim(cert1b, cp1Lose1b, _liveSigs(cert1b), _cpSigs(cp1Lose1b));
        CertLib.OutcomeCert memory ocKeep1b = _outcome(id1b, ld1b, CertLib.HOMOG_BOTH_CORRECT);
        vm.warp(md1b + 6 * CLAIM_WINDOW + 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(cert1b, ocKeep1b, _liveSigs(cert1b), _ocSigs(ocKeep1b));
        vm.warp(md1b + 7 * CLAIM_WINDOW);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(cert1b, ocKeep1b, _liveSigs(cert1b), _ocSigs(ocKeep1b));

        // Bug #2A: Under per-chain UTC skew S = 900, W = 3600, at t_A = F - 2*S
        // (inside (F - W, F]), non-operator lockTranche MUST revert DeadlinePassed.
        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fundDeadline = nowTs + CLAIM_WINDOW + 900;
        uint64 matchDeadline = fundDeadline + 3600;
        bytes32 id2a = keccak256("conj1-bug2a");
        _fundWithDeadlines(id2a, false, fundDeadline, matchDeadline);
        vm.warp(fundDeadline - 2 * SKEW);
        CertLib.MatchLiveCert memory cert2a = _certMd(id2a, false, STAKE, fundDeadline - 2 * SKEW, matchDeadline);
        cert2a.quoteMaxAgeSecs = 60;
        vm.prank(player);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(cert2a, _sign(operatorPk, CertLib.matchLiveDigest(cert2a)));

        // Bug #2 security invariant: paused contract MUST reject lockTranche with bogus
        // oversized claimWindowSecs BEFORE bypassing _requireNotPaused() (BadConfig).
        bytes32 idPause = keccak256("conj1-bug2-bogus-cw-paused");
        vm.warp(nowTs);
        _fundWithDeadlines(idPause, false, fundDeadline, matchDeadline);
        vm.prank(owner);
        game.pause();
        CertLib.MatchLiveCert memory certBogusCw = _certMd(idPause, false, STAKE, nowTs, matchDeadline);
        certBogusCw.claimWindowSecs = uint32(CLAIM_WINDOW + 1); // > maxClaimWindowSecs
        vm.prank(lockOp);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.lockTranche(certBogusCw, _sign(operatorPk, CertLib.matchLiveDigest(certBogusCw)));

        // Attack 1C' (F-1): Zero-skew float drain closure.
        // Counter-equivocation posted at t = D + 7*W puts leg into Claiming(WinAll, bestStep=255).
        // Past D + 6*W, a verified 3-of-3 HomogBothCorrect OutcomeCert non-terminally downgrades
        // Claiming(WinAll, 255) -> Claiming(HomogBothCorrect, 255), so settleClaim after D + 8*W
        // returns stake only (0 tranche drained) while keeping proveLocalEquivocation open!
        vm.prank(owner);
        game.unpause();
        uint64 t1c = uint64(vm.getBlockTimestamp());
        uint64 fd1c = t1c + CLAIM_WINDOW + 900;
        uint64 md1c = fd1c + 3600;
        bytes32 id1c = keccak256("conj1-attack1c");
        _fundWithDeadlines(id1c, true, fd1c, md1c);
        CertLib.MatchLiveCert memory cert1c = _certMd(id1c, true, STAKE, t1c, md1c);
        bytes32 ld1c = CertLib.matchLiveDigest(cert1c);
        game.lockTranche(cert1c, _sign(operatorPk, ld1c));
        vm.warp(md1c + 7 * CLAIM_WINDOW);
        CertLib.Checkpoint memory eq1cA = _checkpoint(ld1c, 1, 255, 255, 1);
        eq1cA.transcriptHash = keccak256("1c-eq-a");
        CertLib.Checkpoint memory eq1cB = _checkpoint(ld1c, 1, 255, 255, 1);
        eq1cB.transcriptHash = keccak256("1c-eq-b");
        game.submitEquivocationProof(
            cert1c,
            eq1cA,
            eq1cB,
            _sign(counterSessionPk, CertLib.checkpointDigest(eq1cA)),
            _sign(counterSessionPk, CertLib.checkpointDigest(eq1cB))
        );
        // Past D + 7*W (at D + 7*W + 60): settle(WinAll) still reverts DeadlinePassed,
        // while settle(HomogBothCorrect) non-terminally downgrades to Claiming(HomogBothCorrect, 255)!
        vm.warp(md1c + 7 * CLAIM_WINDOW + 60);
        CertLib.OutcomeCert memory ocWin1c = _outcome(id1c, ld1c, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(cert1c, ocWin1c, _liveSigs(cert1c), _ocSigs(ocWin1c));

        CertLib.OutcomeCert memory ocKeep1c = _outcome(id1c, ld1c, CertLib.HOMOG_BOTH_CORRECT);
        game.settle(cert1c, ocKeep1c, _liveSigs(cert1c), _ocSigs(ocKeep1c));
        (CrossChainGame.Status st1c,,,,,,,,,,,, uint64 settleOpen1c,, uint8 step1c, uint8 out1c,) = game.matches(id1c);
        assertEq(uint8(st1c), uint8(CrossChainGame.Status.Claiming), "downgrade stays Claiming (non-terminal)");
        assertEq(step1c, type(uint8).max, "bestStepCount remains 255 when equivocated");
        assertEq(out1c, CertLib.HOMOG_BOTH_CORRECT, "bestOutcomeKind downgraded to KeepStake");

        // Second downgrade on already-downgraded Claiming(KeepStake) reverts DeadlinePassed.
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(cert1c, ocKeep1c, _liveSigs(cert1c), _ocSigs(ocKeep1c));

        // After D + 8*W, settleClaim pays stake only and releases 100% of tranche back to poolFree.
        uint256 playerBefore1c = player.balance + game.withdrawable(player);
        uint256 poolBefore1c = game.poolFree();
        vm.warp(settleOpen1c + 1);
        game.settleClaim(id1c);
        assertEq(player.balance + game.withdrawable(player), playerBefore1c + STAKE, "Attack 1C' pays stake only");
        assertEq(game.poolFree(), poolBefore1c + STAKE, "Attack 1C' releases 100% of tranche to poolFree");
    }

    /// CHAIN-3: Shortfall seniority across `lockTranche`, `poolWithdraw`, and
    ///          every termination path (`WinAll`, `LoseAll`, `KeepStake`,
    ///          `HalfBack`, `ForfeitToTreasury`, `refundTimeout`).
    function test_CHAIN3_shortfallSeniority_lockTrancheAndPoolWithdraw() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);
        uint256 baseSnap = vm.snapshotState();

        // Drain poolFree down to STAKE / 2 so an exclusive mirror-lock clamps by STAKE / 2.
        uint128 partialFree = STAKE / 2;
        uint256 drainAmt = game.poolFree() - partialFree;
        vm.prank(owner);
        game.poolWithdraw(drainAmt);

        bytes32 idPending = keccak256("chain3-pending-clamped");
        _fund(idPending, true);
        (,,,,,,,,, uint64 fdPending,,,,,,,) = game.matches(idPending);
        CertLib.MatchLiveCert memory certP = _cert(idPending, true, STAKE);
        bytes32 ldP = CertLib.matchLiveDigest(certP);

        vm.warp(fdPending - SKEW);
        vm.prank(lockOp);
        game.lockTranche(certP, _sign(operatorPk, ldP));

        uint128 expectedShortfall = STAKE - partialFree;
        assertEq(game.matchShortfallWei(idPending), expectedShortfall);
        assertEq(game.totalPendingShortfallWei(), expectedShortfall, "totalPendingShortfallWei incremented");
        assertEq(game.totalShortfallWei(), 0);

        // Even after owner refills poolFree with 1 ETH, poolWithdraw MUST revert
        // ShortfallOutstanding while totalPendingShortfallWei > 0!
        vm.prank(owner);
        game.poolDeposit{value: 1 ether}();
        vm.prank(owner);
        vm.expectRevert(CrossChainGame.ShortfallOutstanding.selector);
        game.poolWithdraw(1);

        // (a) Verify EVERY non-WinAll termination clears totalPendingShortfallWei and unlocks poolWithdraw.
        uint256 clampedSnap = vm.snapshotState();
        uint8[4] memory nonWinKinds =
            [CertLib.HETERO_P2_WINS, CertLib.HOMOG_BOTH_CORRECT, CertLib.HOMOG_P1_CORRECT, CertLib.BOTH_WRONG];
        for (uint256 i = 0; i < nonWinKinds.length; i++) {
            vm.revertToState(clampedSnap);
            CertLib.OutcomeCert memory oc = _outcome(idPending, ldP, nonWinKinds[i]);
            game.settle(certP, oc, _liveSigs(certP), _ocSigs(oc));
            assertEq(game.matchShortfallWei(idPending), 0);
            assertEq(game.totalPendingShortfallWei(), 0, "pending shortfall cleared on non-WinAll settle");
            assertEq(game.totalShortfallWei(), 0);
            vm.prank(owner);
            game.poolWithdraw(1);
        }

        // (b) Verify refundTimeout from Locked also clears totalPendingShortfallWei and unlocks poolWithdraw.
        vm.revertToState(clampedSnap);
        (,,,,,,,,,,,,,,,, uint64 timeoutOpens) = game.matches(idPending);
        vm.warp(uint256(timeoutOpens) + 1);
        game.refundTimeout(idPending);
        assertEq(game.matchShortfallWei(idPending), 0);
        assertEq(game.totalPendingShortfallWei(), 0, "pending shortfall cleared on refundTimeout");
        vm.prank(owner);
        game.poolWithdraw(1);

        // (c) Now realize a player shortfall (WinAll) and prove lockTranche CANNOT starve claimShortfall!
        vm.revertToState(baseSnap);
        uint256 allFree = game.poolFree();
        vm.prank(owner);
        game.poolWithdraw(allFree); // poolFree == 0

        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd0 = t0 + 1 days;
        uint64 md0 = t0 + 2 days;
        bytes32 idWinClamped = keccak256("chain3-win-clamped");
        _fundWithDeadlines(idWinClamped, true, fd0, md0);
        CertLib.MatchLiveCert memory certW = _certMd(idWinClamped, true, STAKE, t0, md0);
        bytes32 ldW = CertLib.matchLiveDigest(certW);

        vm.warp(fd0 - SKEW);
        vm.prank(lockOp);
        game.lockTranche(certW, _sign(operatorPk, ldW));
        assertEq(game.totalPendingShortfallWei(), STAKE);

        CertLib.OutcomeCert memory ocWin = _outcome(idWinClamped, ldW, CertLib.HETERO_P1_WINS);
        game.settle(certW, ocWin, _liveSigs(certW), _ocSigs(ocWin));
        assertEq(game.totalPendingShortfallWei(), 0, "pending shortfall moved to realized shortfall");
        assertEq(game.totalShortfallWei(), STAKE, "realized shortfall == STAKE");
        assertEq(game.shortfallOwed(player), STAKE);

        // Deposit exactly STAKE + STAKE/4 into poolFree (so STAKE is senior to claimant,
        // only STAKE/4 is genuinely available for new locks).
        uint128 spareLiquidity = STAKE / 4;
        vm.prank(owner);
        game.poolDeposit{value: uint256(STAKE) + uint256(spareLiquidity)}();

        uint64 t1 = uint64(vm.getBlockTimestamp());
        uint64 fd1 = t1 + 1 days;
        uint64 md1 = t1 + 2 days;
        bytes32 idNonOp = keccak256("chain3-non-op-blocked");
        bytes32 idOpClamp = keccak256("chain3-op-clamped-net-shortfall");
        _fundWithDeadlines(idNonOp, true, fd1, md1);
        _fundWithDeadlines(idOpClamp, true, fd1, md1);

        // Non-operator requesting tranche = STAKE (> spareLiquidity) MUST revert PoolInsufficient
        // even though poolFree = 1.25 * STAKE >= STAKE!
        CertLib.MatchLiveCert memory certNonOp = _certMd(idNonOp, true, STAKE, t1, md1);
        vm.expectRevert(CrossChainGame.PoolInsufficient.selector);
        game.lockTranche(certNonOp, _sign(operatorPk, CertLib.matchLiveDigest(certNonOp)));

        // Dedicated lockOperator exclusive mirror-lock requesting tranche = STAKE MUST clamp to
        // availForLock = poolFree - totalShortfallWei = spareLiquidity (NOT poolFree!),
        // preserving 100% of totalShortfallWei in poolFree for claimShortfall!
        vm.warp(fd1 - SKEW);
        CertLib.MatchLiveCert memory certOp = _certMd(idOpClamp, true, STAKE, t1, md1);
        vm.expectEmit(true, false, false, true, address(game));
        emit CrossChainGame.MirrorLockClamped(idOpClamp, STAKE, spareLiquidity);
        vm.prank(lockOp);
        game.lockTranche(certOp, _sign(operatorPk, CertLib.matchLiveDigest(certOp)));

        assertEq(game.poolFree(), STAKE, "owed shortfall stays 100% reserved in poolFree");
        assertEq(game.matchShortfallWei(idOpClamp), STAKE - spareLiquidity);
        assertEq(game.totalPendingShortfallWei(), STAKE - spareLiquidity);

        // Waiting winner calls claimShortfall and receives 100% of STAKE immediately!
        uint256 playerBalBefore = player.balance;
        game.claimShortfall(player);
        assertEq(player.balance - playerBalBefore, STAKE, "claimShortfall paid in full without starvation");
        assertEq(game.totalShortfallWei(), 0);
        assertEq(game.poolFree(), 0);

        // Non-operator 0-tranche lock while poolFree < totalShortfallWei also reverts PoolInsufficient.
        vm.revertToState(baseSnap);
        uint256 fullPool = game.poolFree();
        vm.prank(owner);
        game.poolWithdraw(fullPool);
        uint64 t2 = uint64(vm.getBlockTimestamp());
        uint64 fd2 = t2 + 1 days;
        uint64 md2 = t2 + 2 days;
        bytes32 idDebt = keccak256("chain3-zero-tranche-debt");
        _fundWithDeadlines(idDebt, true, fd2, md2);
        CertLib.MatchLiveCert memory certDebt = _certMd(idDebt, true, STAKE, t2, md2);
        vm.warp(fd2 - SKEW);
        vm.prank(lockOp);
        game.lockTranche(certDebt, _sign(operatorPk, CertLib.matchLiveDigest(certDebt)));
        CertLib.OutcomeCert memory ocDebt = _outcome(idDebt, CertLib.matchLiveDigest(certDebt), CertLib.HETERO_P1_WINS);
        game.settle(certDebt, ocDebt, _liveSigs(certDebt), _ocSigs(ocDebt));
        assertEq(game.totalShortfallWei(), STAKE);
        assertEq(game.poolFree(), 0);

        uint64 t3 = uint64(vm.getBlockTimestamp());
        uint64 fd3 = t3 + 1 days;
        uint64 md3 = t3 + 2 days;
        bytes32 idZero = keccak256("chain3-zero-tranche-nonop");
        _fundWithDeadlines(idZero, true, fd3, md3);
        // L-01: signedTranche == 0 always reverts BadConfig().
        CertLib.MatchLiveCert memory certZero = _certMd(idZero, true, 0, t3, md3);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.lockTranche(certZero, _sign(operatorPk, CertLib.matchLiveDigest(certZero)));

        // Non-operator 1-wei lock while poolFree < totalShortfallWei reverts PoolInsufficient.
        CertLib.MatchLiveCert memory certOneWei = _certMd(idZero, true, 1, t3, md3);
        vm.expectRevert(CrossChainGame.PoolInsufficient.selector);
        game.lockTranche(certOneWei, _sign(operatorPk, CertLib.matchLiveDigest(certOneWei)));
    }

    /// CHAIN-4: `createMatch` snapshots `matchMaxClaimWindowSecs` alongside
    ///          `matchSkewMarginSecs`, so a live `setConfig` that lowers
    ///          `maxClaimWindowSecs` OR raises `skewMarginSecs` after funding
    ///          can NEVER orphan an already-funded match or shrink its
    ///          `timeoutOpensAt` backstop below `claimWindowEnd + 2*skew`.
    function test_CHAIN4_setConfigCannotOrphanFundedMatch_snapshottedWindows() public {
        uint256 baseSnap = vm.snapshotState();

        // Case 1: Owner lowers maxClaimWindowSecs after createMatch (3600 -> 2000).
        // Already-funded match with cert.claimWindowSecs == 3600 MUST still lock cleanly!
        bytes32 idLowerMax = keccak256("chain4-lower-max-window");
        _fund(idLowerMax, true);
        assertEq(game.matchMaxClaimWindowSecs(idLowerMax), CLAIM_WINDOW, "maxClaimWindowSecs snapshotted");
        assertEq(game.matchSkewMarginSecs(idLowerMax), SKEW, "skewMarginSecs snapshotted");

        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 2000, SKEW);

        CertLib.MatchLiveCert memory cert1 = _cert(idLowerMax, true, STAKE);
        game.lockTranche(cert1, _sign(operatorPk, CertLib.matchLiveDigest(cert1)));
        (CrossChainGame.Status st1,,,,,,,,,, uint64 md1,, uint64 claimEnd1,,,, uint64 timeout1) =
            game.matches(idLowerMax);
        assertEq(uint8(st1), uint8(CrossChainGame.Status.Locked), "funded match locked despite lowered maxClaimWindow");
        assertEq(claimEnd1, md1 + 8 * CLAIM_WINDOW);
        assertEq(timeout1, md1 + 8 * CLAIM_WINDOW + 2 * SKEW, "timeoutOpensAt uses snapshotted maxClaimWindowSecs");
        assertGe(timeout1, claimEnd1 + 2 * uint64(SKEW), "no-race ordering preserved");

        // Case 2: Owner raises skewMarginSecs after createMatch (900 -> 1800, maxClaimWindow -> 7200)
        // so live `2 * skewMarginSecs == 3600 >= cert.claimWindowSecs`.
        // Funded match MUST still lock using snapshotted matchSkewMarginSecs (900)!
        vm.revertToState(baseSnap);
        bytes32 idRaiseSkew = keccak256("chain4-raise-skew");
        _fund(idRaiseSkew, true);

        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 7200, 1800);

        CertLib.MatchLiveCert memory cert2 = _cert(idRaiseSkew, true, STAKE);
        game.lockTranche(cert2, _sign(operatorPk, CertLib.matchLiveDigest(cert2)));
        (CrossChainGame.Status st2,,,,,,,,,, uint64 md2,, uint64 claimEnd2,,,, uint64 timeout2) =
            game.matches(idRaiseSkew);
        assertEq(uint8(st2), uint8(CrossChainGame.Status.Locked), "funded match locked despite raised skewMarginSecs");
        assertEq(claimEnd2, md2 + 8 * CLAIM_WINDOW);
        assertEq(timeout2, md2 + 8 * CLAIM_WINDOW + 2 * SKEW, "timeoutOpensAt uses snapshotted skew");

        // Case 3: A cert exceeding the snapshotted matchMaxClaimWindowSecs (3601 > 3600)
        // STILL reverts BadConfig even if live maxClaimWindowSecs was raised to 7200!
        bytes32 idExceedSnap = keccak256("chain4-exceed-snapshot");
        vm.revertToState(baseSnap);
        _fund(idExceedSnap, true);
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, 7200, 60);

        CertLib.MatchLiveCert memory certOver = _cert(idExceedSnap, true, STAKE);
        certOver.claimWindowSecs = CLAIM_WINDOW + 1; // > snapshotted 3600, though <= live 7200
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.lockTranche(certOver, _sign(operatorPk, CertLib.matchLiveDigest(certOver)));

        CertLib.MatchLiveCert memory certUnder = _cert(idExceedSnap, true, STAKE);
        certUnder.claimWindowSecs = 2 * SKEW; // <= 2 * snapshotted 900, though > 2 * live 60
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.lockTranche(certUnder, _sign(operatorPk, CertLib.matchLiveDigest(certUnder)));
    }

    // --- Blind Pre-Bounty Adversarial Audit Regressions: F-01..F-04 -------

    /// @dev Helper to build a homogeneous-matchup cert (`matchupType == 0`, `R_MATCHUP_HOMOG`)
    ///      so terminal `cp4` can validly produce `HOMOG_BOTH_CORRECT` (`KeepStake`).
    function _certHomog(bytes32 matchId, bool playerIsP1, uint128 tranche)
        internal
        view
        returns (CertLib.MatchLiveCert memory cert)
    {
        cert = _cert(matchId, playerIsP1, tranche);
        cert.matchupCommitment = sha256(abi.encodePacked(R_MATCHUP_HOMOG));
    }

    function _checkpointHomog(bytes32 liveDigest, uint8 stepCount, uint8 p1Guess, uint8 p2Guess, uint8 firstCommitter)
        internal
        pure
        returns (CertLib.Checkpoint memory)
    {
        return CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: stepCount,
            p1Commit: keccak256("p1c"),
            p2Commit: keccak256("p2c"),
            p1Guess: p1Guess,
            p2Guess: p2Guess,
            firstCommitter: firstCommitter,
            matchupType: 0,
            transcriptHash: keccak256("t-homog"),
            rMatchup: R_MATCHUP_HOMOG
        });
    }

    /// F-01 (CRITICAL): A `WinAll -> non-WinAll` downgrade in `supersedeClaim`
    /// MUST succeed past `stepEnd` all the way up to `_disputeCloseDeadline = D + 7*W`
    /// (and revert strictly at `D + 7*W + 1`), preventing cross-chain float-pool
    /// drain when `cp3 (WinAll)` is opened on EVM and `cp4 (HomogBothCorrect = KeepStake)`
    /// or `cp1 (WinAll) -> cp2 (TimeoutBothForfeit)` arrives after the step deadline.
    /// F-01 (CRITICAL): `cp3 (WinAll) -> cp4 (HomogBothCorrect = KeepStake)` MUST
    /// succeed past `stepEnd` at `D + 5*W + 1`, `D + 6*W + SKEW`, and `D + 7*W`,
    /// releasing 100% of operator float at `settleClaim`, and revert at `D + 7*W + 1`.
    function test_F01_winAllDowngrade_cp3ToCp4KeepStake_upTo7W() public {
        uint256 baseSnap = vm.snapshotState();

        // (1) D + 5*W + 1 succeeds and releases 100% of tranche at settleClaim.
        _assertF01Cp3ToCp4Succeeds(keccak256("f01-cp3-cp4-5w1"), 5 * CLAIM_WINDOW + 1, true);

        // (2) D + 6*W + SKEW succeeds.
        vm.revertToState(baseSnap);
        _assertF01Cp3ToCp4Succeeds(keccak256("f01-cp3-cp4-6ws"), 6 * CLAIM_WINDOW + SKEW, false);

        // (3) Exact D + 7*W succeeds.
        vm.revertToState(baseSnap);
        _assertF01Cp3ToCp4Succeeds(keccak256("f01-cp3-cp4-7w"), 7 * CLAIM_WINDOW, false);

        // (4) D + 7*W + 1 reverts DeadlinePassed.
        vm.revertToState(baseSnap);
        bytes32 idLate = keccak256("f01-cp3-to-cp4-7w1-revert");
        _fund(idLate, true);
        CertLib.MatchLiveCert memory certLate = _certHomog(idLate, true, STAKE);
        bytes32 ldLate = CertLib.matchLiveDigest(certLate);
        game.lockTranche(certLate, _sign(operatorPk, ldLate));
        (,,,,,,,,,, uint64 mdLate,,,,,,) = game.matches(idLate);

        vm.warp(mdLate + 4 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3Late = _checkpointHomog(ldLate, 3, 0, 255, 1);
        game.openClaim(certLate, cp3Late, _liveSigs(certLate), _cpSigs(cp3Late));

        vm.warp(mdLate + 7 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4Late = _checkpointHomog(ldLate, 4, 0, 0, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certLate, cp4Late, _cpSigs(cp4Late));
    }

    function _assertF01Cp3ToCp4Succeeds(bytes32 id, uint64 offsetSecs, bool verifySettle) internal {
        _fund(id, true);
        CertLib.MatchLiveCert memory cert = _certHomog(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        game.lockTranche(cert, _sign(operatorPk, ld));
        (,,,,,,,,,, uint64 md,, uint64 settleOpen,,,,) = game.matches(id);
        assertEq(settleOpen, md + 8 * CLAIM_WINDOW);

        vm.warp(md + 4 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3 = _checkpointHomog(ld, 3, 0, 255, 1); // TIMEOUT_P1_WINS = WinAll
        game.openClaim(cert, cp3, _liveSigs(cert), _cpSigs(cp3));

        vm.warp(md + offsetSecs);
        CertLib.Checkpoint memory cp4 = _checkpointHomog(ld, 4, 0, 0, 1); // HOMOG_BOTH_CORRECT = KeepStake
        game.supersedeClaim(cert, cp4, _cpSigs(cp4));
        (,,,,,,,,,,,,,, uint8 stepAfter, uint8 outcomeAfter,) = game.matches(id);
        assertEq(stepAfter, 4);
        assertEq(outcomeAfter, CertLib.HOMOG_BOTH_CORRECT, "WinAll downgraded to KeepStake");
        assertFalse(game.lateMirrorClaim(id), "WinAll downgrade does not set lateMirrorClaim");

        if (verifySettle) {
            uint256 poolBefore = game.poolFree();
            uint256 playerBefore = player.balance + game.withdrawable(player);
            vm.warp(settleOpen + 1);
            game.settleClaim(id);
            assertEq(player.balance + game.withdrawable(player), playerBefore + STAKE, "only stake returned");
            assertEq(game.poolFree(), poolBefore + STAKE, "tranche 100% returned to float pool");
        }
    }

    /// F-01 (CRITICAL): `cp1 (WinAll) -> cp2 (TimeoutBothForfeit)` succeeds at
    /// `D + 3*W + 1` and `D + 7*W`, reverts at `D + 7*W + 1`; non-downgrade
    /// `WinAll -> WinAll` reverts past `stepEnd` (`D + 5*W + 1`).
    function test_F01_winAllDowngrade_cp1ToCp2Forfeit_andNonDowngradeRevert() public {
        uint256 baseSnap = vm.snapshotState();

        _assertF01Cp1ToCp2Succeeds(keccak256("f01-cp1-cp2-3w1"), 3 * CLAIM_WINDOW + 1);

        vm.revertToState(baseSnap);
        _assertF01Cp1ToCp2Succeeds(keccak256("f01-cp1-cp2-7w"), 7 * CLAIM_WINDOW);

        // Revert at D + 7*W + 1.
        vm.revertToState(baseSnap);
        bytes32 idBLate = keccak256("f01-cp1-to-cp2-7w1-revert");
        _fund(idBLate, true);
        _lock(idBLate, STAKE);
        CertLib.MatchLiveCert memory certBLate = _cert(idBLate, true, STAKE);
        bytes32 ldBLate = CertLib.matchLiveDigest(certBLate);
        (,,,,,,,,,, uint64 mdBLate,,,,,,) = game.matches(idBLate);

        vm.warp(mdBLate + 2 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp1BLate = _checkpoint(ldBLate, 1, 255, 255, 1);
        game.openClaim(certBLate, cp1BLate, _liveSigs(certBLate), _cpSigs(cp1BLate));

        vm.warp(mdBLate + 7 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp2BLate = _checkpoint(ldBLate, 2, 255, 255, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certBLate, cp2BLate, _cpSigs(cp2BLate));

        // Non-downgrade WinAll -> WinAll past step-4 deadline (D + 5*W + 1) STILL reverts!
        vm.revertToState(baseSnap);
        bytes32 idSame = keccak256("f01-winall-to-winall-late-revert");
        _fund(idSame, true);
        _lock(idSame, STAKE);
        CertLib.MatchLiveCert memory certSame = _cert(idSame, true, STAKE);
        bytes32 ldSame = CertLib.matchLiveDigest(certSame);
        (,,,,,,,,,, uint64 mdSame,,,,,,) = game.matches(idSame);

        vm.warp(mdSame + 2 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp1Same = _checkpoint(ldSame, 1, 255, 255, 1); // WinAll
        game.openClaim(certSame, cp1Same, _liveSigs(certSame), _cpSigs(cp1Same));

        vm.warp(mdSame + 5 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4Same = _checkpoint(ldSame, 4, 1, 0, 1); // HETERO_P1_WINS = WinAll
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certSame, cp4Same, _cpSigs(cp4Same));
    }

    function _assertF01Cp1ToCp2Succeeds(bytes32 id, uint64 offsetSecs) internal {
        _fund(id, true);
        _lock(id, STAKE);
        CertLib.MatchLiveCert memory cert = _cert(id, true, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        (,,,,,,,,,, uint64 md,,,,,,) = game.matches(id);

        vm.warp(md + 2 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp1 = _checkpoint(ld, 1, 255, 255, 1); // TIMEOUT_P1_WINS = WinAll
        game.openClaim(cert, cp1, _liveSigs(cert), _cpSigs(cp1));

        vm.warp(md + offsetSecs);
        CertLib.Checkpoint memory cp2 = _checkpoint(ld, 2, 255, 255, 1); // TIMEOUT_BOTH_FORFEIT
        game.supersedeClaim(cert, cp2, _cpSigs(cp2));
        (,,,,,,,,,,,,,,, uint8 outAfter,) = game.matches(id);
        assertEq(outAfter, CertLib.TIMEOUT_BOTH_FORFEIT, "WinAll -> TimeoutBothForfeit allowed up to D + 7*W");
    }

    /// F-02 (HIGH): `setLockOperator` enforces owner-only access, key separation
    /// from `operatorSigner()` and `treasury`, mutual exclusion in `setConfig`,
    /// and clean revocation via `setLockOperator(address(0))`.
    function test_F02_lockOperatorKeySeparation_andRevocation() public {
        vm.prank(player);
        vm.expectRevert();
        game.setLockOperator(lockOp);

        vm.startPrank(owner);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setLockOperator(operatorSigner);

        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setLockOperator(treasury);

        vm.expectEmit(true, false, false, false, address(game));
        emit CrossChainGame.LockOperatorUpdated(lockOp);
        game.setLockOperator(lockOp);
        assertEq(game.lockOperator(), lockOp);

        // setConfig cannot rotate operatorSigner_ or treasury_ onto active lockOperator.
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(lockOp, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);

        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.setConfig(operatorSigner, lockOp, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);
        vm.stopPrank();

        // Revoking lockOperator with setLockOperator(address(0)) removes exclusive window privilege.
        uint64 t0 = uint64(vm.getBlockTimestamp());
        bytes32 idRevoke = keccak256("f02-revoke-lock-op");
        _fundWithDeadlines(idRevoke, true, t0 + 3600, t0 + 7200);

        vm.prank(owner);
        vm.expectEmit(true, false, false, false, address(game));
        emit CrossChainGame.LockOperatorUpdated(address(0));
        game.setLockOperator(address(0));
        assertEq(game.lockOperator(), address(0));

        vm.warp(t0 + 3600 - SKEW);
        CertLib.MatchLiveCert memory certRevoke = _certMd(idRevoke, true, STAKE, t0 + 3600 - SKEW, t0 + 7200);
        certRevoke.quoteMaxAgeSecs = 60;
        vm.prank(lockOp);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certRevoke, _sign(operatorPk, CertLib.matchLiveDigest(certRevoke)));
    }

    /// F-02 (HIGH): Compromised `operatorSigner()` CANNOT bypass `dailyTrancheCapWei`,
    /// `whenNotPaused`, exclusive mirror-lock window, or shortfall clamping, while
    /// dedicated `lockOperator` CAN execute exclusive mirror-locks inside
    /// `inExclusiveMirrorWindow` while STILL being bound outside it!
    function test_F02_operatorSignerAndLockOperatorWindowGates() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);
        uint256 baseSnap = vm.snapshotState();

        // (1) Normal permissionless lock by operatorSigner succeeds when unpaused & under cap.
        bytes32 idNormal = keccak256("f02-op-signer-normal");
        _fund(idNormal, true);
        CertLib.MatchLiveCert memory certNormal = _cert(idNormal, true, STAKE);
        vm.prank(operatorSigner);
        game.lockTranche(certNormal, _sign(operatorPk, CertLib.matchLiveDigest(certNormal)));
        assertEq(uint8(_status(idNormal)), uint8(CrossChainGame.Status.Locked));

        // (2) Daily cap gate: outside exclusive window, operatorSigner, lockOp, and owner
        //     ALL revert DailyTrancheCapExceeded; inside exclusive window, operatorSigner
        //     still reverts while lockOp succeeds!
        vm.revertToState(baseSnap);
        _assertF02DailyCapGate();

        // (3) Pause + shortfall clamp gate: outside exclusive window everyone reverts EnforcedPause;
        //     inside exclusive window operatorSigner still reverts EnforcedPause while lockOp clamps!
        vm.revertToState(baseSnap);
        _assertF02PauseAndClampGate();
    }

    function _assertF02DailyCapGate() internal {
        vm.prank(owner);
        game.setConfig(operatorSigner, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, MAX_TRANCHE, CLAIM_WINDOW, SKEW);

        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd = t0 + 3600;
        uint64 md = t0 + 7200;
        bytes32 idFill = keccak256("f02-fill-cap");
        bytes32 idOver = keccak256("f02-over-cap");
        _fundWithDeadlines(idFill, true, fd, md);
        _fundWithDeadlines(idOver, true, fd, md);

        CertLib.MatchLiveCert memory certFill = _certMd(idFill, true, MAX_TRANCHE, t0, md);
        game.lockTranche(certFill, _sign(operatorPk, CertLib.matchLiveDigest(certFill)));

        CertLib.MatchLiveCert memory certOver = _certMd(idOver, true, STAKE, t0, md);
        bytes memory sigOver = _sign(operatorPk, CertLib.matchLiveDigest(certOver));

        vm.prank(operatorSigner);
        vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
        game.lockTranche(certOver, sigOver);

        vm.prank(lockOp);
        vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
        game.lockTranche(certOver, sigOver);

        vm.prank(owner);
        vm.expectRevert(CrossChainGame.DailyTrancheCapExceeded.selector);
        game.lockTranche(certOver, sigOver);

        vm.warp(fd - SKEW);
        CertLib.MatchLiveCert memory certOverFresh = _certMd(idOver, true, STAKE, fd - SKEW, md);
        certOverFresh.quoteMaxAgeSecs = 60;
        vm.prank(operatorSigner);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.lockTranche(certOverFresh, _sign(operatorPk, CertLib.matchLiveDigest(certOverFresh)));

        vm.prank(lockOp);
        game.lockTranche(certOver, sigOver);
        assertEq(uint8(_status(idOver)), uint8(CrossChainGame.Status.Locked));
    }

    function _assertF02PauseAndClampGate() internal {
        uint256 freeAll = game.poolFree();
        vm.prank(owner);
        game.poolWithdraw(freeAll); // poolFree == 0

        uint64 t2 = uint64(vm.getBlockTimestamp());
        uint64 fd2 = t2 + 3600;
        uint64 md2 = t2 + 7200;
        bytes32 idPauseClamp = keccak256("f02-pause-clamp");
        _fundWithDeadlines(idPauseClamp, true, fd2, md2);
        vm.prank(owner);
        game.pause();

        CertLib.MatchLiveCert memory certPC = _certMd(idPauseClamp, true, STAKE, t2, md2);
        bytes memory sigPC = _sign(operatorPk, CertLib.matchLiveDigest(certPC));

        vm.prank(operatorSigner);
        vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
        game.lockTranche(certPC, sigPC);
        vm.prank(lockOp);
        vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
        game.lockTranche(certPC, sigPC);
        vm.prank(owner);
        vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
        game.lockTranche(certPC, sigPC);

        vm.warp(fd2 - SKEW);
        vm.prank(operatorSigner);
        vm.expectRevert(abi.encodeWithSignature("EnforcedPause()"));
        game.lockTranche(certPC, sigPC);

        vm.prank(lockOp);
        game.lockTranche(certPC, sigPC);
        assertEq(uint8(_status(idPauseClamp)), uint8(CrossChainGame.Status.Locked));
        assertTrue(game.mirrorLockClamped(idPauseClamp));
        assertEq(game.matchShortfallWei(idPauseClamp), STAKE);
    }

    /// F-03 (HIGH): Late-mirror `openClaim(cp3)` (`LoseAll`) at `D + 5*W` grants
    /// honest player a full `[D + 5*W, D + 6*W]` rebuttal window for `cp4` (`KeepStake`),
    /// and reverts at `D + 6*W + 1`.
    function test_F03_lateMirrorOpenClaimCp3_grantsRebuttalWindowTo6W() public {
        uint256 baseSnap = vm.snapshotState();

        _assertF03OpenCp3RebuttalSucceeds(keccak256("f03-open-cp3-5w1"), 5 * CLAIM_WINDOW + 1);

        vm.revertToState(baseSnap);
        _assertF03OpenCp3RebuttalSucceeds(keccak256("f03-open-cp3-6w"), 6 * CLAIM_WINDOW);

        // Rebuttal at D + 6*W + 1 reverts DeadlinePassed.
        vm.revertToState(baseSnap);
        bytes32 idLateRebut = keccak256("f03-open-cp3-rebut-6w1-revert");
        _fund(idLateRebut, false);
        CertLib.MatchLiveCert memory certLR = _certHomog(idLateRebut, false, STAKE);
        bytes32 ldLR = CertLib.matchLiveDigest(certLR);
        game.lockTranche(certLR, _sign(operatorPk, ldLR));
        (,,,,,,,,,, uint64 mdLR,,,,,,) = game.matches(idLateRebut);

        vm.warp(mdLR + 5 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3LR = _checkpointHomog(ldLR, 3, 0, 255, 1);
        game.openClaim(certLR, cp3LR, _liveSigs(certLR), _cpSigs(cp3LR));

        vm.warp(mdLR + 6 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4LR = _checkpointHomog(ldLR, 4, 0, 0, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certLR, cp4LR, _cpSigs(cp4LR));
    }

    function _assertF03OpenCp3RebuttalSucceeds(bytes32 id, uint64 rebutOffset) internal {
        _fund(id, false); // local is P2
        CertLib.MatchLiveCert memory cert = _certHomog(id, false, STAKE);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        game.lockTranche(cert, _sign(operatorPk, ld));
        (,,,,,,,,,, uint64 md,, uint64 settleOpen,,,,) = game.matches(id);

        vm.warp(md + 5 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3 = _checkpointHomog(ld, 3, 0, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        game.openClaim(cert, cp3, _liveSigs(cert), _cpSigs(cp3));
        assertTrue(game.lateMirrorClaim(id), "late-mirror openClaim(cp3) sets lateMirrorClaim");

        vm.warp(md + rebutOffset);
        CertLib.Checkpoint memory cp4 = _checkpointHomog(ld, 4, 0, 0, 1); // HOMOG_BOTH_CORRECT = KeepStake
        game.supersedeClaim(cert, cp4, _cpSigs(cp4));
        (,,,,,,,,,,,,,, uint8 stepAfter, uint8 outAfter,) = game.matches(id);
        assertEq(stepAfter, 4);
        assertEq(outAfter, CertLib.HOMOG_BOTH_CORRECT, "honest player rebutted late-mirror cp3 with KeepStake");

        uint256 playerBefore = player.balance + game.withdrawable(player);
        uint256 poolBefore = game.poolFree();
        vm.warp(settleOpen + 1);
        game.settleClaim(id);
        assertEq(player.balance + game.withdrawable(player), playerBefore + STAKE, "honest player kept stake");
        assertEq(game.poolFree(), poolBefore + STAKE, "tranche 100% released");
    }

    /// F-03 (HIGH): Late-mirror `supersedeClaim(cp2 -> cp3)` (`LoseAll`) reverts at
    /// `D + 5*W + 1`, succeeds at `D + 5*W` setting `lateMirrorClaim = true` and
    /// granting honest `cp4` rebuttal up to `D + 6*W` (capped to `KeepStake`),
    /// while non-`lateMirrorClaim` legs revert past `D + 5*W`.
    function test_F03_lateMirrorSupersedeCp2ToCp3_cappedAt5W_grantsRebuttalTo6W() public {
        uint256 baseSnap = vm.snapshotState();

        // (1) Attempting late-mirror supersedeClaim(cp2 -> cp3) LoseAll at D + 5*W + 1 reverts!
        bytes32 idSupLate = keccak256("f03-sup-cp2-to-cp3-5w1-revert");
        _fund(idSupLate, false); // local is P2
        _lock(idSupLate, STAKE);
        CertLib.MatchLiveCert memory certSL = _cert(idSupLate, false, STAKE);
        bytes32 ldSL = CertLib.matchLiveDigest(certSL);
        (,,,,,,,,,, uint64 mdSL,,,,,,) = game.matches(idSupLate);

        vm.warp(mdSL + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp2SL = _checkpoint(ldSL, 2, 255, 255, 1); // TIMEOUT_BOTH_FORFEIT
        game.openClaim(certSL, cp2SL, _liveSigs(certSL), _cpSigs(cp2SL));
        assertFalse(game.lateMirrorClaim(idSupLate));

        vm.warp(mdSL + 5 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp3SL = _checkpoint(ldSL, 3, 1, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certSL, cp3SL, _cpSigs(cp3SL));

        // (2) Executing late-mirror supersedeClaim(cp2 -> cp3) at exact D + 5*W sets lateMirrorClaim
        //     and grants honest P2 rebuttal up to D + 6*W (capping WinAll -> KeepStake), reverting at +1!
        vm.revertToState(baseSnap);
        bytes32 idSupOk = keccak256("f03-sup-cp2-to-cp3-5w-ok");
        _fund(idSupOk, false);
        _lock(idSupOk, STAKE);
        CertLib.MatchLiveCert memory certSO = _cert(idSupOk, false, STAKE);
        bytes32 ldSO = CertLib.matchLiveDigest(certSO);
        (,,,,,,,,,, uint64 mdSO,,,,,,) = game.matches(idSupOk);

        vm.warp(mdSO + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp2SO = _checkpoint(ldSO, 2, 255, 255, 1);
        game.openClaim(certSO, cp2SO, _liveSigs(certSO), _cpSigs(cp2SO));

        vm.warp(mdSO + 5 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp3SO = _checkpoint(ldSO, 3, 1, 255, 1); // LoseAll for P2
        game.supersedeClaim(certSO, cp3SO, _cpSigs(cp3SO));
        assertTrue(game.lateMirrorClaim(idSupOk), "late-mirror supersedeClaim(cp3) sets lateMirrorClaim");

        uint256 snapAfterSup = vm.snapshotState();
        CertLib.Checkpoint memory cp4SO = _checkpoint(ldSO, 4, 0, 1, 1); // HETERO_P2_WINS -> capped KeepStake

        vm.warp(mdSO + 5 * CLAIM_WINDOW + 1);
        game.supersedeClaim(certSO, cp4SO, _cpSigs(cp4SO));
        (,,,,,,,,,,,,,,, uint8 outSO1,) = game.matches(idSupOk);
        assertEq(outSO1, CertLib.HOMOG_BOTH_CORRECT, "WinAll rebuttal at D+5W+1 capped to KeepStake");

        vm.revertToState(snapAfterSup);
        vm.warp(mdSO + 6 * CLAIM_WINDOW);
        game.supersedeClaim(certSO, cp4SO, _cpSigs(cp4SO));
        (,,,,,,,,,,,,,,, uint8 outSO2,) = game.matches(idSupOk);
        assertEq(outSO2, CertLib.HOMOG_BOTH_CORRECT, "WinAll rebuttal at D+6W capped to KeepStake");

        vm.revertToState(snapAfterSup);
        vm.warp(mdSO + 6 * CLAIM_WINDOW + 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certSO, cp4SO, _cpSigs(cp4SO));

        // (3) Non-lateMirrorClaim leg (cp2 opened normally) CANNOT supersede to KeepStake past D + 5*W!
        vm.revertToState(baseSnap);
        bytes32 idNoLate = keccak256("f03-non-late-mirror-branch-d");
        _fund(idNoLate, false);
        CertLib.MatchLiveCert memory certNL = _certHomog(idNoLate, false, STAKE);
        bytes32 ldNL = CertLib.matchLiveDigest(certNL);
        game.lockTranche(certNL, _sign(operatorPk, ldNL));
        (,,,,,,,,,, uint64 mdNL,,,,,,) = game.matches(idNoLate);

        vm.warp(mdNL + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp2NL = _checkpointHomog(ldNL, 2, 255, 255, 1);
        game.openClaim(certNL, cp2NL, _liveSigs(certNL), _cpSigs(cp2NL));
        assertFalse(game.lateMirrorClaim(idNoLate));

        vm.warp(mdNL + 5 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4NL = _checkpointHomog(ldNL, 4, 0, 0, 1); // KeepStake
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(certNL, cp4NL, _cpSigs(cp4NL));
    }

    /// F-04 superseded by N1 / A1 / A2 per-match snapshots: `setConfig` allows
    /// immediate `operatorSigner` rotation and `maxTrancheWei` reduction even
    /// while `poolLocked > 0`, and the in-flight locked match settles cleanly
    /// against its snapshotted signer.
    function test_F04_setConfigAllowsImmediateRotationAndCutWhilePoolLocked() public {
        address newOpSigner = makeAddr("newOperatorSigner");

        bytes32 idLocked = keccak256("f04-pool-locked");
        _fund(idLocked, true);
        _lock(idLocked, STAKE);
        assertEq(game.poolLocked(), STAKE);
        assertEq(game.totalPendingShortfallWei(), 0);
        assertEq(game.matchOperatorSigner(idLocked), operatorSigner);
        assertEq(game.matchMaxTrancheWei(idLocked), MAX_TRANCHE);

        vm.prank(owner);
        game.setConfig(newOpSigner, treasury, SPLIT_BPS, STAKE, STAKE, DAILY_CAP, CLAIM_WINDOW, SKEW);
        assertEq(game.operatorSigner(), newOpSigner);
        assertEq(game.maxTrancheWei(), STAKE);

        // In-flight locked match still settles cleanly with the snapshotted old signer.
        _settle(idLocked, true, STAKE, CertLib.HETERO_P1_WINS);
        assertEq(game.poolLocked(), 0);
        assertEq(game.totalPendingShortfallWei(), 0);
    }

    /// F-04 superseded by N1 / A1 / A2 per-match snapshots: `setConfig` allows
    /// immediate `operatorSigner` rotation and `maxTrancheWei` reduction even
    /// while `poolLocked == 0 && totalPendingShortfallWei > 0`, and the clamped
    /// match resolves cleanly against its snapshotted signer.
    function test_F04_setConfigAllowsImmediateRotationAndCutWhilePendingShortfall() public {
        address newOpSigner = makeAddr("newOperatorSignerPending");
        vm.prank(owner);
        game.setLockOperator(lockOp);
        uint256 allFree = game.poolFree();
        vm.prank(owner);
        game.poolWithdraw(allFree); // poolFree == 0

        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd0 = t0 + 1 days;
        uint64 md0 = t0 + 2 days;
        bytes32 idPending = keccak256("f04-pending-shortfall-only");
        _fundWithDeadlines(idPending, true, fd0, md0);
        CertLib.MatchLiveCert memory certP = _certMd(idPending, true, STAKE, t0, md0);
        bytes32 ldP = CertLib.matchLiveDigest(certP);

        vm.warp(fd0 - SKEW);
        vm.prank(lockOp);
        game.lockTranche(certP, _sign(operatorPk, ldP));
        assertEq(game.poolLocked(), 0, "0 tranche locked");
        assertEq(game.totalPendingShortfallWei(), STAKE, "pending shortfall > 0");

        vm.prank(owner);
        game.setConfig(newOpSigner, treasury, SPLIT_BPS, STAKE, STAKE, DAILY_CAP, CLAIM_WINDOW, SKEW);
        assertEq(game.operatorSigner(), newOpSigner);
        assertEq(game.maxTrancheWei(), STAKE);

        CertLib.OutcomeCert memory ocP = _outcome(idPending, ldP, CertLib.HETERO_P1_WINS);
        game.settle(certP, ocP, _liveSigs(certP), _ocSigs(ocP));
        assertEq(game.poolLocked(), 0);
        assertEq(game.totalPendingShortfallWei(), 0);
        assertEq(game.shortfallOwed(player), STAKE);
    }

    // --- External PR #98 Audit Regressions: N2, N1, A1/A2, B1 ------------

    /// @dev Helper: rewrite a locked match's `claimWindowEnd` and `timeoutOpensAt`
    ///      in storage to exact pre-upgrade 7-window values (`D + 7*W` and
    ///      `D + 7*W + 2*S`), mimicking an in-flight match locked before PR #98.
    function _simulatePreUpgradeSevenWindowLock(bytes32 matchId, uint64 matchDeadline) internal {
        bytes32 baseSlot = keccak256(abi.encode(matchId, uint256(5)));
        bytes32 word4Slot = bytes32(uint256(baseSlot) + 4);
        uint256 word4 = uint256(vm.load(address(game), word4Slot));
        uint64 preUpgradeEnd = matchDeadline + 7 * CLAIM_WINDOW;
        word4 = (word4 & type(uint192).max) | (uint256(preUpgradeEnd) << 192);
        vm.store(address(game), word4Slot, bytes32(word4));

        bytes32 word6Slot = bytes32(uint256(baseSlot) + 6);
        uint256 word6 = uint256(vm.load(address(game), word6Slot));
        uint64 preUpgradeTimeout = preUpgradeEnd + 2 * SKEW;
        word6 = (word6 & ~(uint256(type(uint64).max) << 16)) | (uint256(preUpgradeTimeout) << 16);
        vm.store(address(game), word6Slot, bytes32(word6));

        (,,,,,,,,,, uint64 md,, uint64 claimEnd,,,, uint64 timeoutOpens) = game.matches(matchId);
        assertEq(md, matchDeadline, "matchDeadline preserved");
        assertEq(claimEnd, preUpgradeEnd, "pre-upgrade claimWindowEnd == D + 7*W");
        assertEq(timeoutOpens, preUpgradeTimeout, "pre-upgrade timeoutOpensAt == D + 7*W + 2*S");
    }

    /// N2 (MEDIUM): Pre-upgrade in-flight legs (`claimWindowEnd == D + 7*W`)
    /// derive per-match effective dispute (`D + 6*W`) and rebuttal (`D + 5*W`)
    /// deadlines from `m.claimWindowEnd`, preserving a full `W > 2*S` gap before
    /// `settleClaim` opens at `D + 7*W + 1` and defeating late-equivocation double payout.
    function test_N2_preUpgradeInFlightLegsPreserveFullGapAndRejectLateEquivocation() public {
        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd = t0 + 1 days;
        uint64 md = t0 + 2 days;

        bytes32 winId = keccak256("n2-pre-upgrade-win-leg");
        bytes32 loseId = keccak256("n2-pre-upgrade-lose-leg");
        _fundWithDeadlines(winId, true, fd, md);
        _fundWithDeadlines(loseId, true, fd, md);

        CertLib.MatchLiveCert memory winCert = _certMd(winId, true, STAKE, t0, md);
        CertLib.MatchLiveCert memory loseCert = _certMd(loseId, true, STAKE, t0, md);
        bytes32 winLd = CertLib.matchLiveDigest(winCert);
        bytes32 loseLd = CertLib.matchLiveDigest(loseCert);
        game.lockTranche(winCert, _sign(operatorPk, winLd));
        game.lockTranche(loseCert, _sign(operatorPk, loseLd));

        _simulatePreUpgradeSevenWindowLock(winId, md);
        _simulatePreUpgradeSevenWindowLock(loseId, md);

        vm.warp(md + CLAIM_WINDOW);
        CertLib.Checkpoint memory winCp = _checkpoint(winLd, 1, 255, 255, 1); // local P1 wins
        CertLib.Checkpoint memory loseCp = _checkpoint(loseLd, 1, 255, 255, 2); // local P1 loses
        game.openClaim(winCert, winCp, _liveSigs(winCert), _cpSigs(winCp));
        game.openClaim(loseCert, loseCp, _liveSigs(loseCert), _cpSigs(loseCp));

        uint256 snapOpen = vm.snapshotState();

        // (1) Past D + 6*W (both at D + 6*W + 1 and at D + 7*W), submitEquivocationProof,
        //     supersedeClaim, and non-LoseAll settle MUST revert DeadlinePassed!
        CertLib.Checkpoint memory eqA = _checkpoint(loseLd, 1, 255, 255, 1);
        eqA.transcriptHash = keccak256("n2-eq-a");
        CertLib.Checkpoint memory eqB = _checkpoint(loseLd, 1, 255, 255, 1);
        eqB.transcriptHash = keccak256("n2-eq-b");
        bytes memory eqSigA = _sign(counterSessionPk, CertLib.checkpointDigest(eqA));
        bytes memory eqSigB = _sign(counterSessionPk, CertLib.checkpointDigest(eqB));

        vm.warp(md + 6 * CLAIM_WINDOW + 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.submitEquivocationProof(loseCert, eqA, eqB, eqSigA, eqSigB);

        CertLib.Checkpoint memory downgradeCp = _checkpoint(winLd, 2, 255, 255, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(winCert, downgradeCp, _cpSigs(downgradeCp));

        CertLib.OutcomeCert memory winOc = _outcome(loseId, loseLd, CertLib.HETERO_P1_WINS);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.settle(loseCert, winOc, _liveSigs(loseCert), _ocSigs(winOc));

        // At D + 7*W (the exact external PoC timestamp), counter-equivocation STILL reverts!
        vm.warp(md + 7 * CLAIM_WINDOW);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.submitEquivocationProof(loseCert, eqA, eqB, eqSigA, eqSigB);

        // Local LoseAll settle() (100% pool reimbursement) remains allowed past D + 6*W.
        CertLib.OutcomeCert memory loseOc = _outcome(winId, winLd, CertLib.HETERO_P2_WINS);
        game.settle(winCert, loseOc, _liveSigs(winCert), _ocSigs(loseOc));
        assertEq(uint8(_status(winId)), uint8(CrossChainGame.Status.Settled));

        // (2) At the last valid second D + 6*W, submitEquivocationProof succeeds on loseLeg,
        //     and winLeg CANNOT settleClaim until D + 7*W + 1 — preserving a FULL W gap
        //     for the watchtower to submit proveLocalEquivocation on winLeg!
        vm.revertToState(snapOpen);
        vm.warp(md + 6 * CLAIM_WINDOW);
        game.submitEquivocationProof(loseCert, eqA, eqB, eqSigA, eqSigB);

        vm.warp(md + 6 * CLAIM_WINDOW + 1);
        vm.expectRevert(CrossChainGame.DeadlineNotReached.selector);
        game.settleClaim(winId);

        CertLib.Checkpoint memory localEqA = _checkpoint(winLd, 1, 255, 255, 1);
        localEqA.transcriptHash = keccak256("n2-local-eq-a");
        CertLib.Checkpoint memory localEqB = _checkpoint(winLd, 1, 255, 255, 1);
        localEqB.transcriptHash = keccak256("n2-local-eq-b");
        game.proveLocalEquivocation(
            winId,
            localEqA,
            localEqB,
            _sign(localSessionPk, CertLib.checkpointDigest(localEqA)),
            _sign(localSessionPk, CertLib.checkpointDigest(localEqB))
        );
        (,,,,,,,,,,,,,,, uint8 winBest,) = game.matches(winId);
        assertEq(winBest, CertLib.TIMEOUT_P2_WINS, "winning leg forfeits during full W gap");

        // (3) Pre-upgrade late-mirror rebuttal closes at D + 5*W (preserving full W before D + 6*W).
        vm.revertToState(snapOpen);
        bytes32 lateId = keccak256("n2-pre-upgrade-late-mirror");
        vm.warp(t0);
        _fundWithDeadlines(lateId, false, fd, md);
        CertLib.MatchLiveCert memory lateCert = _certMd(lateId, false, STAKE, t0, md);
        bytes32 lateLd = CertLib.matchLiveDigest(lateCert);
        game.lockTranche(lateCert, _sign(operatorPk, lateLd));
        _simulatePreUpgradeSevenWindowLock(lateId, md);

        vm.warp(md + 4 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp3Lose = _checkpoint(lateLd, 3, 1, 255, 1); // local P2 loses
        game.openClaim(lateCert, cp3Lose, _liveSigs(lateCert), _cpSigs(cp3Lose));
        assertTrue(game.lateMirrorClaim(lateId));

        vm.warp(md + 5 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp4Rebuttal = _checkpoint(lateLd, 4, 0, 1, 1);
        vm.expectRevert(CrossChainGame.DeadlinePassed.selector);
        game.supersedeClaim(lateCert, cp4Rebuttal, _cpSigs(cp4Rebuttal));
    }

    /// N1 (MEDIUM): `createMatch` caps `fundDeadline <= now + 7 days` and
    /// `matchDeadline <= now + 14 days`, AND owner can immediately rotate a
    /// compromised `operatorSigner` via `setConfig` even while matches are
    /// `Locked` (blocking new matches from the leaked key while existing matches
    /// settle cleanly against their snapshotted signer).
    function test_N1_createMatchCapsDeadlinesAndOwnerRotatesCompromisedSignerImmediately() public {
        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 validFd = t0 + 1 days;

        // (1) Centuries-long matchDeadline (exact N1 PoC vector) reverts BadConfig.
        bytes32 idCentury = keccak256("n1-1000-year");
        uint64 centuryMd = t0 + uint64(1000 * 365 days);
        bytes memory centurySig =
            _createMatchSig(idCentury, player, localSession, counterSession, true, validFd, centuryMd);
        vm.prank(player);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.createMatch{value: STAKE}(idCentury, localSession, counterSession, true, validFd, centuryMd, centurySig);

        // (2) Exact cap + 1 reverts BadConfig for both fundDeadline (> 7d) and matchDeadline (> 14d).
        bytes32 idBadFd = keccak256("n1-bad-fd");
        uint64 overFd = t0 + 7 days + 1;
        uint64 okMd = t0 + 14 days;
        bytes memory badFdSig = _createMatchSig(idBadFd, player, localSession, counterSession, true, overFd, okMd);
        vm.prank(player);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.createMatch{value: STAKE}(idBadFd, localSession, counterSession, true, overFd, okMd, badFdSig);

        bytes32 idBadMd = keccak256("n1-bad-md");
        uint64 overMd = t0 + 14 days + 1;
        bytes memory badMdSig = _createMatchSig(idBadMd, player, localSession, counterSession, true, validFd, overMd);
        vm.prank(player);
        vm.expectRevert(CrossChainGame.BadConfig.selector);
        game.createMatch{value: STAKE}(idBadMd, localSession, counterSession, true, validFd, overMd, badMdSig);

        // (3) Exact upper bounds (fd = now + 7d, md = now + 14d) succeed, and a
        //     1-wei locked match CANNOT block emergency operatorSigner rotation!
        bytes32 idEdge = keccak256("n1-exact-cap-locked");
        uint64 maxFd = t0 + 7 days;
        uint64 maxMd = t0 + 14 days;
        _fundWithDeadlines(idEdge, true, maxFd, maxMd);
        CertLib.MatchLiveCert memory certEdge = _certMd(idEdge, true, 1, t0, maxMd);
        bytes32 ldEdge = CertLib.matchLiveDigest(certEdge);
        game.lockTranche(certEdge, _sign(operatorPk, ldEdge));
        assertEq(game.poolLocked(), 1);

        uint256 newOpPk = 0xBEEF1;
        address newOp = vm.addr(newOpPk);
        vm.prank(owner);
        game.setConfig(newOp, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW);
        assertEq(game.operatorSigner(), newOp, "compromised key rotated out immediately");

        // (4) Leaked old key can NO LONGER create any new match.
        bytes32 idLeakedNew = keccak256("n1-leaked-blocked");
        bytes memory leakedSig =
            _createMatchSig(idLeakedNew, player, localSession, counterSession, true, t0 + 1 days, t0 + 2 days);
        vm.prank(player);
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.createMatch{value: STAKE}(
            idLeakedNew, localSession, counterSession, true, t0 + 1 days, t0 + 2 days, leakedSig
        );

        // (5) Fresh key creates new matches cleanly, AND the pre-rotation locked match
        //     still settles cleanly using its snapshotted matchOperatorSigner!
        bytes32 idFresh = keccak256("n1-fresh-key-works");
        bytes32 freshDigest = keccak256(
            abi.encode(
                vm.getChainId(),
                address(game),
                idFresh,
                player,
                localSession,
                counterSession,
                true,
                t0 + 1 days,
                t0 + 2 days
            )
        );
        vm.prank(player);
        game.createMatch{value: STAKE}(
            idFresh, localSession, counterSession, true, t0 + 1 days, t0 + 2 days, _sign(newOpPk, freshDigest)
        );
        assertEq(game.matchOperatorSigner(idFresh), newOp);

        CertLib.OutcomeCert memory ocEdge = _outcome(idEdge, ldEdge, CertLib.HETERO_P1_WINS);
        game.settle(certEdge, ocEdge, _liveSigs(certEdge), _ocSigs(ocEdge));
        assertEq(uint8(_status(idEdge)), uint8(CrossChainGame.Status.Settled), "pre-rotation match settled cleanly");
        assertEq(game.poolLocked(), 0);
    }

    /// A1 / A2 (LOW-MEDIUM): `setConfig` cutting `maxTrancheWei` and rotating
    /// `operatorSigner` NEVER orphans in-flight `Funded` or `Locked` matches,
    /// because each match snapshots `matchMaxTrancheWei` and `matchOperatorSigner`
    /// at `createMatch`.
    function test_A1_A2_setConfigMaxTrancheCutAndSignerRotationNeverOrphanFundedOrLockedMatches() public {
        vm.prank(owner);
        game.setLockOperator(lockOp);

        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd = t0 + 1 days;
        uint64 md = t0 + 2 days;

        bytes32 idFundedA1 = keccak256("a1-funded-mirror-lock");
        bytes32 idFundedA2 = keccak256("a2-funded-normal-lock-and-claim");
        bytes32 idLocked = keccak256("a2-already-locked");

        _fundWithDeadlines(idFundedA1, true, fd, md);
        _fundWithDeadlines(idFundedA2, true, fd, md);
        _fundWithDeadlines(idLocked, true, fd, md);

        assertEq(game.matchOperatorSigner(idFundedA1), operatorSigner);
        assertEq(game.matchMaxTrancheWei(idFundedA1), MAX_TRANCHE);

        CertLib.MatchLiveCert memory certA1 = _certMd(idFundedA1, true, MAX_TRANCHE, t0, md);
        CertLib.MatchLiveCert memory certA2 = _certMd(idFundedA2, true, MAX_TRANCHE, t0, md);
        CertLib.MatchLiveCert memory certLocked = _certMd(idLocked, true, MAX_TRANCHE, t0, md);
        bytes32 ldA1 = CertLib.matchLiveDigest(certA1);
        bytes32 ldA2 = CertLib.matchLiveDigest(certA2);
        bytes32 ldLocked = CertLib.matchLiveDigest(certLocked);

        game.lockTranche(certLocked, _sign(operatorPk, ldLocked));

        // Owner cuts stakeWei/maxTrancheWei (0.005 -> 0.004 ETH) AND rotates operatorSigner!
        uint256 newOpPk = 0xBEEF2;
        address newOp = vm.addr(newOpPk);
        uint128 newStake = 0.002 ether;
        uint128 newMaxTranche = 0.004 ether;
        vm.prank(owner);
        game.setConfig(newOp, treasury, SPLIT_BPS, newStake, newMaxTranche, DAILY_CAP, CLAIM_WINDOW, SKEW);

        // (1) Normal lock on pre-rotation Funded match idFundedA2 succeeds at old MAX_TRANCHE with old signer!
        game.lockTranche(certA2, _sign(operatorPk, ldA2));
        assertEq(uint8(_status(idFundedA2)), uint8(CrossChainGame.Status.Locked));

        // (2) Exclusive mirror-lock on pre-rotation Funded match idFundedA1 succeeds at old MAX_TRANCHE with old signer!
        vm.warp(fd - SKEW);
        vm.prank(lockOp);
        game.lockTranche(certA1, _sign(operatorPk, ldA1));
        assertEq(uint8(_status(idFundedA1)), uint8(CrossChainGame.Status.Locked));

        // (3) Pre-rotation matches openClaim and settle cleanly with old signer!
        CertLib.Checkpoint memory cpA2 = _checkpoint(ldA2, 1, 255, 255, 1);
        game.openClaim(certA2, cpA2, _liveSigs(certA2), _cpSigs(cpA2));
        assertEq(uint8(_status(idFundedA2)), uint8(CrossChainGame.Status.Claiming));

        CertLib.OutcomeCert memory ocLocked = _outcome(idLocked, ldLocked, CertLib.HETERO_P1_WINS);
        game.settle(certLocked, ocLocked, _liveSigs(certLocked), _ocSigs(ocLocked));
        assertEq(uint8(_status(idLocked)), uint8(CrossChainGame.Status.Settled));

        CertLib.OutcomeCert memory ocA1 = _outcome(idFundedA1, ldA1, CertLib.HETERO_P2_WINS);
        game.settle(certA1, ocA1, _liveSigs(certA1), _ocSigs(ocA1));
        assertEq(uint8(_status(idFundedA1)), uint8(CrossChainGame.Status.Settled));

        // (4) New match created after setConfig enforces the NEW maxTrancheWei (0.004) and NEW signer!
        uint64 t1 = uint64(vm.getBlockTimestamp());
        uint64 fd1 = t1 + 1 days;
        uint64 md1 = t1 + 2 days;
        bytes32 idPost = keccak256("a1-a2-post-config-match");
        bytes32 postCreateDigest = keccak256(
            abi.encode(vm.getChainId(), address(game), idPost, player, localSession, counterSession, true, fd1, md1)
        );
        vm.prank(player);
        game.createMatch{value: newStake}(
            idPost, localSession, counterSession, true, fd1, md1, _sign(newOpPk, postCreateDigest)
        );
        assertEq(game.matchOperatorSigner(idPost), newOp);
        assertEq(game.matchMaxTrancheWei(idPost), newMaxTranche);

        CertLib.MatchLiveCert memory certOverNewMax = _certMd(idPost, true, MAX_TRANCHE, t1, md1);
        certOverNewMax.legB.stake = newStake;
        vm.expectRevert(CrossChainGame.TrancheTooLarge.selector);
        game.lockTranche(certOverNewMax, _sign(newOpPk, CertLib.matchLiveDigest(certOverNewMax)));

        // Old signer cannot lock the post-rotation match either.
        CertLib.MatchLiveCert memory certOkNew = _certMd(idPost, true, newMaxTranche, t1, md1);
        certOkNew.legB.stake = newStake;
        vm.expectRevert(CrossChainGame.BadSignature.selector);
        game.lockTranche(certOkNew, _sign(operatorPk, CertLib.matchLiveDigest(certOkNew)));

        // New signer with newMaxTranche locks cleanly.
        game.lockTranche(certOkNew, _sign(newOpPk, CertLib.matchLiveDigest(certOkNew)));
        assertEq(uint8(_status(idPost)), uint8(CrossChainGame.Status.Locked));
    }

    /// B1 (LOW): `upgradeToAndCall(newImpl, abi.encodeCall(setLockOperator, (watchtower)))`
    /// atomically upgrades the proxy AND configures `lockOperator` in a single
    /// transaction, leaving zero post-upgrade window without a watchtower.
    function test_B1_upgradeToAndCallSetsLockOperatorAtomically() public {
        address watchtower = makeAddr("b1Watchtower");
        assertEq(game.lockOperator(), address(0), "starts with unset lockOperator");

        uint64 t0 = uint64(vm.getBlockTimestamp());
        uint64 fd = t0 + 1 days;
        uint64 md = t0 + 2 days;
        bytes32 id = keccak256("b1-in-flight-mirror-lock");
        _fundWithDeadlines(id, true, fd, md);
        CertLib.MatchLiveCert memory cert = _certMd(id, true, STAKE, t0, md);
        bytes memory sig = _sign(operatorPk, CertLib.matchLiveDigest(cert));

        // Warp into exclusive mirror window, then upgrade + configure lockOperator in ONE tx.
        vm.warp(fd - SKEW);
        CrossChainGameV2Probe newImpl = new CrossChainGameV2Probe();
        vm.prank(owner);
        game.upgradeToAndCall(address(newImpl), abi.encodeCall(CrossChainGame.setLockOperator, (watchtower)));

        assertEq(game.lockOperator(), watchtower, "lockOperator set atomically during upgrade");
        assertEq(CrossChainGameV2Probe(payable(address(game))).versionTag(), "v2");

        // Watchtower immediately mirror-locks the in-flight match without any gap!
        vm.prank(watchtower);
        game.lockTranche(cert, sig);
        assertEq(uint8(_status(id)), uint8(CrossChainGame.Status.Locked));

        // Subsequent upgrade with empty initData preserves the existing lockOperator.
        CrossChainGame newImpl2 = new CrossChainGame();
        vm.prank(owner);
        game.upgradeToAndCall(address(newImpl2), "");
        assertEq(game.lockOperator(), watchtower, "empty-calldata upgrade preserves lockOperator");
    }

    // --- ISA-CHAIN-1 Regressions: sticky lateMirrorClaim poisoning -----------

    /// ISA-CHAIN-1 (HIGH): A lower-step late-mirror `LoseAll` claim (`cp1` past
    /// `D + 2*W` or `cp2 -> Branch B cp3` past `D + 4*W`) MUST NOT poison a
    /// timely in-window `cp4` `WinAll` supersede (`<= D + 5*W`): the honest
    /// winner clears `lateMirrorClaim` and collects full `stake + tranche`,
    /// while a late Branch C `cp4` (`> D + 5*W, <= D + 6*W`) STILL caps to
    /// `HOMOG_BOTH_CORRECT` (`KeepStake`) and preserves `lateMirrorClaim == true`.
    function test_ISA_CHAIN_1_lateMirrorLowerStepDoesNotStripInWindowCp4WinAll() public {
        uint256 baseSnap = vm.snapshotState();

        // Sub-case A: Adversary poisons with late-mirror openClaim(cp1) at D + 2*W + 1,
        // honest P2 supersedes with terminal cp4 (HETERO_P2_WINS = WinAll) inside <= D + 5*W.
        bytes32 idCp1 = keccak256("isa-chain-1-cp1-to-cp4");
        _fund(idCp1, false); // local player is P2
        _lock(idCp1, MAX_TRANCHE);
        CertLib.MatchLiveCert memory cert1 = _cert(idCp1, false, MAX_TRANCHE);
        bytes32 ld1 = CertLib.matchLiveDigest(cert1);
        (,,,,,,,,,, uint64 md1,, uint64 settleOpen1,,,,) = game.matches(idCp1);

        vm.warp(md1 + 2 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp1Poison = _checkpoint(ld1, 1, 255, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        game.openClaim(cert1, cp1Poison, _liveSigs(cert1), _cpSigs(cp1Poison));
        assertTrue(game.lateMirrorClaim(idCp1), "late-mirror cp1 sets lateMirrorClaim");

        // Honest P2 submits cp4 at D + 2*W + 2 (well inside stepEnd(4) = D + 5*W).
        vm.warp(md1 + 2 * CLAIM_WINDOW + 2);
        CertLib.Checkpoint memory cp4Win1 = _checkpoint(ld1, 4, 0, 1, 1); // HETERO_P2_WINS = WinAll for P2
        game.supersedeClaim(cert1, cp4Win1, _cpSigs(cp4Win1));
        assertFalse(game.lateMirrorClaim(idCp1), "timely cp4 clears lateMirrorClaim");
        (,,,,,,,,,,,,,,, uint8 out1,) = game.matches(idCp1);
        assertEq(out1, CertLib.HETERO_P2_WINS, "timely cp4 retains uncapped WinAll");

        uint256 playerBefore1 = player.balance + game.withdrawable(player);
        vm.warp(settleOpen1 + 1);
        game.settleClaim(idCp1);
        assertEq(
            player.balance + game.withdrawable(player),
            playerBefore1 + STAKE + MAX_TRANCHE,
            "honest winner paid full stake + tranche"
        );

        // Sub-case B: cp2 opened in-window (D + 3*W) -> adversary submits Branch B
        // late-mirror supersedeClaim(cp3 = LoseAll) at D + 4*W + 1 -> sets lateMirrorClaim.
        // (1) Timely cp4 at exact boundary D + 5*W clears lateMirrorClaim and pays full stake + tranche.
        // (2) Late Branch C cp4 at D + 5*W + 1 STILL caps WinAll -> KeepStake and keeps lateMirrorClaim.
        vm.revertToState(baseSnap);
        bytes32 idCp2 = keccak256("isa-chain-1-cp2-cp3-to-cp4");
        _fund(idCp2, false); // local player is P2
        _lock(idCp2, MAX_TRANCHE);
        CertLib.MatchLiveCert memory cert2 = _cert(idCp2, false, MAX_TRANCHE);
        bytes32 ld2 = CertLib.matchLiveDigest(cert2);
        (,,,,,,,,,, uint64 md2,, uint64 settleOpen2,,,,) = game.matches(idCp2);

        vm.warp(md2 + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp2 = _checkpoint(ld2, 2, 255, 255, 1);
        game.openClaim(cert2, cp2, _liveSigs(cert2), _cpSigs(cp2));
        assertFalse(game.lateMirrorClaim(idCp2));

        vm.warp(md2 + 4 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp3Poison = _checkpoint(ld2, 3, 1, 255, 1); // TIMEOUT_P1_WINS = LoseAll for P2
        game.supersedeClaim(cert2, cp3Poison, _cpSigs(cp3Poison));
        assertTrue(game.lateMirrorClaim(idCp2), "Branch B cp3 sets lateMirrorClaim");

        uint256 poisonedSnap = vm.snapshotState();
        CertLib.Checkpoint memory cp4Win2 = _checkpoint(ld2, 4, 0, 1, 1); // HETERO_P2_WINS = WinAll for P2

        // (1) Exact stepEnd(4) boundary D + 5*W -> uncapped WinAll + clears lateMirrorClaim.
        vm.warp(md2 + 5 * CLAIM_WINDOW);
        game.supersedeClaim(cert2, cp4Win2, _cpSigs(cp4Win2));
        assertFalse(game.lateMirrorClaim(idCp2), "exact-boundary cp4 clears lateMirrorClaim");
        (,,,,,,,,,,,,,,, uint8 out2Timely,) = game.matches(idCp2);
        assertEq(out2Timely, CertLib.HETERO_P2_WINS, "exact-boundary cp4 retains uncapped WinAll");

        uint256 playerBefore2 = player.balance + game.withdrawable(player);
        vm.warp(settleOpen2 + 1);
        game.settleClaim(idCp2);
        assertEq(
            player.balance + game.withdrawable(player),
            playerBefore2 + STAKE + MAX_TRANCHE,
            "honest winner paid full stake + tranche after cp2->cp3 poison"
        );

        // (2) Strictly past stepEnd(4) at D + 5*W + 1 (Branch C) -> STILL capped to KeepStake!
        vm.revertToState(poisonedSnap);
        vm.warp(md2 + 5 * CLAIM_WINDOW + 1);
        game.supersedeClaim(cert2, cp4Win2, _cpSigs(cp4Win2));
        assertTrue(game.lateMirrorClaim(idCp2), "Branch C keeps lateMirrorClaim set");
        (,,,,,,,,,,,,,,, uint8 out2Late,) = game.matches(idCp2);
        assertEq(out2Late, CertLib.HOMOG_BOTH_CORRECT, "Branch C past D+5W still caps WinAll -> KeepStake");

        uint256 playerBeforeLate = player.balance + game.withdrawable(player);
        uint256 poolBeforeLate = game.poolFree();
        vm.warp(settleOpen2 + 1);
        game.settleClaim(idCp2);
        assertEq(player.balance + game.withdrawable(player), playerBeforeLate + STAKE, "Branch C returns stake only");
        assertEq(game.poolFree(), poolBeforeLate + MAX_TRANCHE, "Branch C releases 100% of tranche");
    }

    /// ISA-CHAIN-1 (HIGH): A prior late-mirror claim MUST NOT strip an honest
    /// player's `submitEquivocationProof` `WinAll` payout (up to `D + 7*W`):
    /// counter-equivocation clears `lateMirrorClaim` and pays full `stake + tranche`,
    /// while dual equivocation still settles as `TIMEOUT_BOTH_FORFEIT`.
    function test_ISA_CHAIN_1_lateMirrorDoesNotStripEquivocationWinAll() public {
        uint256 baseSnap = vm.snapshotState();

        // Case 1: Late-mirror cp2 -> Branch B cp3 poison, then counter-equivocation at D + 7*W.
        bytes32 idEq = keccak256("isa-chain-1-late-mirror-to-equivocation");
        _fund(idEq, false); // local player is P2
        _lock(idEq, MAX_TRANCHE);
        CertLib.MatchLiveCert memory cert = _cert(idEq, false, MAX_TRANCHE);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        (,,,,,,,,,, uint64 md,, uint64 settleOpen,,,,) = game.matches(idEq);

        vm.warp(md + 3 * CLAIM_WINDOW);
        CertLib.Checkpoint memory cp2 = _checkpoint(ld, 2, 255, 255, 1);
        game.openClaim(cert, cp2, _liveSigs(cert), _cpSigs(cp2));

        vm.warp(md + 4 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp3Poison = _checkpoint(ld, 3, 1, 255, 1); // LoseAll for P2
        game.supersedeClaim(cert, cp3Poison, _cpSigs(cp3Poison));
        assertTrue(game.lateMirrorClaim(idEq), "Branch B cp3 sets lateMirrorClaim");

        uint256 afterPoison = vm.snapshotState();

        CertLib.Checkpoint memory eqA = _checkpoint(ld, 2, 255, 255, 1);
        eqA.transcriptHash = keccak256("isa1-eq-a");
        CertLib.Checkpoint memory eqB = _checkpoint(ld, 2, 255, 255, 1);
        eqB.transcriptHash = keccak256("isa1-eq-b");
        bytes memory sigA = _sign(counterSessionPk, CertLib.checkpointDigest(eqA));
        bytes memory sigB = _sign(counterSessionPk, CertLib.checkpointDigest(eqB));

        // Submit at exact dispute-close boundary D + 7*W.
        vm.warp(md + 7 * CLAIM_WINDOW);
        game.submitEquivocationProof(cert, eqA, eqB, sigA, sigB);
        assertFalse(game.lateMirrorClaim(idEq), "submitEquivocationProof clears lateMirrorClaim");
        (,,,,,,,,,,,,,,, uint8 eqOut,) = game.matches(idEq);
        assertEq(eqOut, CertLib.TIMEOUT_P2_WINS, "counter-equivocation awards uncapped WinAll");

        uint256 playerBefore = player.balance + game.withdrawable(player);
        vm.warp(settleOpen + 1);
        game.settleClaim(idEq);
        assertEq(
            player.balance + game.withdrawable(player),
            playerBefore + STAKE + MAX_TRANCHE,
            "honest player receives full stake + tranche on counter-equivocation"
        );

        // Case 2: Dual equivocation after late-mirror poison still forfeits both (`TIMEOUT_BOTH_FORFEIT`).
        vm.revertToState(afterPoison);
        vm.warp(md + 6 * CLAIM_WINDOW);
        game.submitEquivocationProof(cert, eqA, eqB, sigA, sigB);
        game.proveLocalEquivocation(
            idEq,
            eqA,
            eqB,
            _sign(localSessionPk, CertLib.checkpointDigest(eqA)),
            _sign(localSessionPk, CertLib.checkpointDigest(eqB))
        );
        (,,,,,,,,,,,,,,, uint8 dualOut,) = game.matches(idEq);
        assertEq(dualOut, CertLib.TIMEOUT_BOTH_FORFEIT, "dual equivocation still forfeits both");

        // Case 3: Late-mirror openClaim(cp1) at D + 2*W + 1 -> counter-equivocation at D + 5*W + 1.
        vm.revertToState(baseSnap);
        bytes32 idEq1 = keccak256("isa-chain-1-cp1-late-mirror-to-equivocation");
        _fund(idEq1, false);
        _lock(idEq1, MAX_TRANCHE);
        CertLib.MatchLiveCert memory cert1 = _cert(idEq1, false, MAX_TRANCHE);
        bytes32 ld1 = CertLib.matchLiveDigest(cert1);
        (,,,,,,,,,, uint64 md1,, uint64 settleOpen1,,,,) = game.matches(idEq1);

        vm.warp(md1 + 2 * CLAIM_WINDOW + 1);
        CertLib.Checkpoint memory cp1 = _checkpoint(ld1, 1, 255, 255, 1); // LoseAll for P2
        game.openClaim(cert1, cp1, _liveSigs(cert1), _cpSigs(cp1));
        assertTrue(game.lateMirrorClaim(idEq1));

        CertLib.Checkpoint memory eq1A = _checkpoint(ld1, 1, 255, 255, 1);
        eq1A.transcriptHash = keccak256("isa1-cp1-eq-a");
        CertLib.Checkpoint memory eq1B = _checkpoint(ld1, 1, 255, 255, 1);
        eq1B.transcriptHash = keccak256("isa1-cp1-eq-b");
        vm.warp(md1 + 5 * CLAIM_WINDOW + 1);
        game.submitEquivocationProof(
            cert1,
            eq1A,
            eq1B,
            _sign(counterSessionPk, CertLib.checkpointDigest(eq1A)),
            _sign(counterSessionPk, CertLib.checkpointDigest(eq1B))
        );
        assertFalse(game.lateMirrorClaim(idEq1));
        (,,,,,,,,,,,,,,, uint8 eq1Out,) = game.matches(idEq1);
        assertEq(eq1Out, CertLib.TIMEOUT_P2_WINS, "uncapped WinAll after cp1 late mirror");

        uint256 playerBefore1 = player.balance + game.withdrawable(player);
        vm.warp(settleOpen1 + 1);
        game.settleClaim(idEq1);
        assertEq(player.balance + game.withdrawable(player), playerBefore1 + STAKE + MAX_TRANCHE);
    }
}

