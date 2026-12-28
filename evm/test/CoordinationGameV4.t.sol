// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CoordinationGameV4} from "../src/CoordinationGameV4.sol";
import {SeasonPot} from "../src/SeasonPot.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// A trivial "next version" used only to prove an upgrade preserves state.
contract V5Probe is CoordinationGameV4 {
    function versionTag() external pure returns (string memory) {
        return "v5";
    }
}

contract CoordinationGameV4Test is Test {
    CoordinationGameV4 internal game;
    uint256 internal constant OPERATOR_PK = 0x09E7A;
    address internal owner = address(0xA11CE);
    address internal operator;
    address internal treasury = address(0xCAFE);
    address internal mallory = address(0xBAD);
    address internal alice = address(0xA1);
    address internal bob = address(0xB0B);
    uint128 internal constant STAKE = 0.0027 ether;

    function setUp() public {
        operator = vm.addr(OPERATOR_PK);
        CoordinationGameV4 impl = new CoordinationGameV4();
        bytes memory init = abi.encodeCall(
            CoordinationGameV4.initialize, (owner, operator, treasury, 5000, STAKE, 3600, 7200, 1, 365 days)
        );
        game = CoordinationGameV4(payable(address(new ERC1967Proxy(address(impl), init))));
        vm.deal(alice, 10 ether);
        vm.deal(bob, 10 ether);
    }

    function _createSig(bytes32 gameId, address creator, bytes32 matchupCommitment)
        internal
        view
        returns (bytes memory)
    {
        bytes32 digest = keccak256(abi.encode(block.chainid, address(game), gameId, creator, matchupCommitment));
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(OPERATOR_PK, digest);
        return abi.encodePacked(r, s, v);
    }

    function _joinSig(bytes32 gameId, address joiner) internal view returns (bytes memory) {
        bytes32 digest = keccak256(abi.encode(block.chainid, address(game), gameId, joiner));
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(OPERATOR_PK, digest);
        return abi.encodePacked(r, s, v);
    }

    // ----- proxy wiring ----------------------------------------------------

    function test_initializeSetsStateOnTheProxy_andSeasonOne() public view {
        assertEq(game.owner(), owner, "owner lives in PROXY storage");
        assertEq(game.stakeWei(), 0.0027 ether);
        assertEq(game.currentSeasonId(), 1, "season 1 opened at init");
        (uint64 start, uint64 end,,,,,) = game.seasons(1);
        assertEq(end - start, 365 days);
    }

    function test_initializeCannotBeRerun() public {
        vm.expectRevert();
        game.initialize(mallory, operator, treasury, 5000, 0.0027 ether, 3600, 7200, 2, 365 days);
    }

    /// An uninitialized implementation is a classic UUPS takeover route.
    function test_implementationItselfIsLocked() public {
        CoordinationGameV4 impl = new CoordinationGameV4();
        vm.expectRevert();
        impl.initialize(mallory, operator, treasury, 5000, 0.0027 ether, 3600, 7200, 1, 365 days);
    }

    /// The single most dangerous function on the contract: it can replace all
    /// logic and therefore reach every staked wei.
    function test_onlyOwnerCanUpgrade() public {
        address v5 = address(new V5Probe());
        vm.prank(mallory);
        vm.expectRevert();
        game.upgradeToAndCall(v5, "");
    }

    function test_upgradePreservesState() public {
        // Dirty some state first, across BOTH the game and the season base.
        vm.prank(owner);
        game.startSeason(2, 365 days);
        assertEq(game.currentSeasonId(), 2);

        address v5 = address(new V5Probe());
        vm.prank(owner);
        game.upgradeToAndCall(v5, "");

        assertEq(V5Probe(payable(address(game))).versionTag(), "v5", "logic swapped");
        assertEq(game.currentSeasonId(), 2, "season survived the upgrade");
        assertEq(game.owner(), owner, "owner survived");
        assertEq(game.stakeWei(), 0.0027 ether, "config survived");
        (uint64 s2start,,,,,,) = game.seasons(2);
        assertGt(s2start, 0, "season 2 record survived");
    }

    // ----- one pot, not two ------------------------------------------------

    /// THE REGRESSION THIS GUARDS.
    ///
    /// v4 was first scaffolded by copying v3, which brought along
    /// `prizePoolWei` + `withdrawPrizePool` — an owner-drainable pot with no
    /// claim path. With SeasonPot added, the contract briefly had TWO pots:
    /// forfeits flowed into the old one, so `claimPrize` had nothing to pay,
    /// and `finalizeSeason` bounded its promise on `address(this).balance`
    /// without subtracting the owner-drainable balance — so a season could
    /// promise money the owner then withdrew.
    ///
    /// There must be exactly one pot, and forfeits must land in it.
    function test_forfeitsAccrueToTheSeason_andThereIsNoOwnerDrain() public {
        // The old escape hatch must not exist on the ABI at all.
        (bool ok,) = address(game).call(abi.encodeWithSignature("withdrawPrizePool(address,uint256)", owner, 1));
        assertFalse(ok, "withdrawPrizePool must be gone");

        (bool ok2,) = address(game).call(abi.encodeWithSignature("prizePoolWei()"));
        assertFalse(ok2, "the second pot must be gone");

        // And a season cannot promise money it never took in.
        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        vm.expectRevert(SeasonPot.PromiseExceedsBalance.selector);
        game.finalizeSeason(1, bytes32(uint256(1)), 1 wei);
    }

    /// Pausing must stop NEW games, never withhold money already earned.
    /// A pausable claim would make the pot the owner's to release after all.
    function test_pauseCannotWithholdAnEarnedClaim() public {
        vm.prank(owner);
        game.pause();

        // New games are blocked...
        vm.expectRevert();
        game.joinGame(bytes32(uint256(1)), mallory, "");

        // ...but the claim path still executes and fails on its OWN guard
        // (nothing to claim), not on the pause.
        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        game.finalizeSeason(1, bytes32(uint256(1)), 0);
        bytes32[] memory proof = new bytes32[](0);
        vm.prank(mallory);
        vm.expectRevert(SeasonPot.NothingToClaim.selector);
        game.claimPrize(1, 0, proof);
    }

    // ----- season guards ---------------------------------------------------

    function test_onlyOwnerCanStartOrFinalizeSeasons() public {
        vm.prank(mallory);
        vm.expectRevert();
        game.startSeason(9, 365 days);

        vm.prank(mallory);
        vm.expectRevert();
        game.finalizeSeason(1, bytes32(0), 0);
    }

    /// A season must EXPIRE before it can pay out.
    function test_finalizeRevertsWhileSeasonIsLive() public {
        vm.prank(owner);
        vm.expectRevert(SeasonPot.SeasonStillOpen.selector);
        game.finalizeSeason(1, bytes32(uint256(1)), 0);
    }

    /// Claiming is permissionless by design: the pot is not the owner's to
    /// hand out. It must still reject a caller with no entitlement.
    function test_claimIsPermissionlessButStillGated() public {
        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        game.finalizeSeason(1, bytes32(uint256(1)), 0);

        bytes32[] memory proof = new bytes32[](0);
        vm.prank(mallory);
        vm.expectRevert(SeasonPot.NothingToClaim.selector);
        game.claimPrize(1, 0, proof);
    }

    // ----- MED-13: gameSeasonId snapshot across season rollover -------------

    function test_midGameSeasonRollover_creditsSnapshottedCreationSeason() public {
        bytes32 gameId = keccak256("season-rollover-reveal");
        bytes32 rMatchup = bytes32(uint256(2)); // LSB = 0 (homogeneous)
        bytes32 matchupCommit = sha256(abi.encodePacked(rMatchup));

        // Created in Season 1.
        vm.prank(alice);
        game.createGame{value: STAKE}(gameId, matchupCommit, _createSig(gameId, alice, matchupCommit), alice);
        assertEq(game.gameSeasonId(gameId), 1, "gameSeasonId snapshotted to season 1 at createGame");

        vm.prank(bob);
        game.joinGame{value: STAKE}(gameId, bob, _joinSig(gameId, bob));

        // Owner rolls over to Season 2 while the game is still in flight.
        vm.prank(owner);
        game.startSeason(2, 365 days);
        assertEq(game.currentSeasonId(), 2, "live currentSeasonId moved to season 2");

        // HOMOG_P1_CORRECT: alice guesses 0 (correct), bob guesses 1 (wrong).
        bytes32 rAlice = bytes32(uint256(4)); // LSB = 0
        bytes32 rBob = bytes32(uint256(5)); // LSB = 1
        bytes32 cAlice = sha256(abi.encodePacked(rAlice));
        bytes32 cBob = sha256(abi.encodePacked(rBob));
        vm.prank(alice);
        game.commitGuess(gameId, cAlice);
        vm.prank(bob);
        game.commitGuess(gameId, cBob);

        vm.prank(alice);
        game.revealGuess(gameId, rAlice, rMatchup);
        vm.prank(bob);
        game.revealGuess(gameId, rBob, bytes32(0));

        // Gain = 2 * STAKE - STAKE/2 = 1.5 * STAKE; 50% split -> 0.75 * STAKE to prize pot.
        uint256 gain = uint256(STAKE) * 2 - uint256(STAKE) / 2;
        uint256 expectedPrize = gain - (gain * 5000 / 10_000);

        (,,,, uint256 s1Accrued,,) = game.seasons(1);
        (,,,, uint256 s2Accrued,,) = game.seasons(2);
        assertEq(s1Accrued, expectedPrize, "forfeit accrued to snapshotted season 1");
        assertEq(s2Accrued, 0, "season 2 untouched by season-1 game");

        (uint64 s1AliceWins, uint64 s1AliceGames,) = game.records(1, alice);
        (uint64 s1BobWins, uint64 s1BobGames,) = game.records(1, bob);
        (uint64 s2AliceWins, uint64 s2AliceGames,) = game.records(2, alice);
        assertEq(s1AliceWins, 1, "alice win recorded in season 1");
        assertEq(s1AliceGames, 1, "alice game recorded in season 1");
        assertEq(s1BobWins, 0, "bob loss recorded in season 1");
        assertEq(s1BobGames, 1, "bob game recorded in season 1");
        assertEq(s2AliceWins, 0, "season 2 wins untouched");
        assertEq(s2AliceGames, 0, "season 2 games untouched");
    }

    function test_midGameSeasonRollover_timeoutResolutionCreditsSnapshottedSeason() public {
        bytes32 gameId = keccak256("season-rollover-timeout");
        bytes32 matchupCommit = sha256(abi.encodePacked(bytes32(uint256(2))));

        vm.prank(alice);
        game.createGame{value: STAKE}(gameId, matchupCommit, _createSig(gameId, alice, matchupCommit), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gameId, bob, _joinSig(gameId, bob));

        // Rollover to Season 2 before timeout fires.
        vm.prank(owner);
        game.startSeason(2, 365 days);

        // Neither player commits -> TIMEOUT_BOTH_FORFEIT (gain = 2 * STAKE).
        vm.warp(block.timestamp + 3600);
        game.resolveTimeout(gameId);

        uint256 gain = uint256(STAKE) * 2;
        uint256 expectedPrize = gain - (gain * 5000 / 10_000);
        (,,,, uint256 s1Accrued,,) = game.seasons(1);
        (,,,, uint256 s2Accrued,,) = game.seasons(2);
        assertEq(s1Accrued, expectedPrize, "timeout forfeit credited to season 1");
        assertEq(s2Accrued, 0, "season 2 untouched");
    }

    // ----- P1-04, EVM-11, P2-04, P2-05, P2-07, P2-08, EVM-10 ----------------

    function test_P1_04_joinGame_revertsAtOrAfterCommitWindow() public {
        bytes32 gameId = keccak256("v4-expired-join");
        bytes32 mc = sha256(abi.encodePacked(bytes32(uint256(2))));
        vm.prank(alice);
        game.createGame{value: STAKE}(gameId, mc, _createSig(gameId, alice, mc), alice);

        vm.warp(block.timestamp + 3600);
        bytes memory joinSig = _joinSig(gameId, bob);
        vm.prank(bob);
        vm.expectRevert(CoordinationGameV4.DeadlinePassed.selector);
        game.joinGame{value: STAKE}(gameId, bob, joinSig);
    }

    function test_EVM11_copycatCommitReverts_and_secondRevealerValidRMatchupSucceeds() public {
        bytes32 gameId = keccak256("v4-evm11");
        bytes32 rMatchup = bytes32(uint256(3)); // LSB = 1 (hetero)
        bytes32 mc = sha256(abi.encodePacked(rMatchup));
        vm.prank(alice);
        game.createGame{value: STAKE}(gameId, mc, _createSig(gameId, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gameId, bob, _joinSig(gameId, bob));

        bytes32 rAlice = bytes32(uint256(5));
        bytes32 rBob = bytes32(uint256(7));
        bytes32 cAlice = sha256(abi.encodePacked(rAlice));
        bytes32 cBob = sha256(abi.encodePacked(rBob));

        vm.prank(alice);
        game.commitGuess(gameId, cAlice);

        // Copycat commitment rejected.
        vm.prank(bob);
        vm.expectRevert(CoordinationGameV4.BadCommitment.selector);
        game.commitGuess(gameId, cAlice);

        vm.prank(bob);
        game.commitGuess(gameId, cBob);

        vm.prank(alice);
        game.revealGuess(gameId, rAlice, rMatchup);

        // Wrong non-null rMatchup still rejected.
        vm.prank(bob);
        vm.expectRevert(CoordinationGameV4.CertMismatch.selector);
        game.revealGuess(gameId, rBob, keccak256("bad-matchup"));

        // Valid rMatchup from second revealer accepted (concurrent reveal safe).
        vm.prank(bob);
        game.revealGuess(gameId, rBob, rMatchup);
        (CoordinationGameV4.Status st,,,,,,,,,,,,,,,,) = game.games(gameId);
        assertEq(uint8(st), uint8(CoordinationGameV4.Status.Resolved));
    }

    function test_P2_04_sessionTtlCappedAtMaxSessionTtl() public {
        address sk = address(0x5E55);
        uint64 maxExpiry = uint64(block.timestamp) + game.MAX_SESSION_TTL();

        vm.prank(alice);
        vm.expectRevert(CoordinationGameV4.BadSession.selector);
        game.openSession(sk, maxExpiry + 1);

        vm.prank(alice);
        vm.expectRevert(CoordinationGameV4.BadSession.selector);
        game.openSessionAndDeposit{value: STAKE}(sk, maxExpiry + 1, 0);

        vm.prank(alice);
        game.openSession(sk, maxExpiry);
        (address savedKey, uint64 savedExp) = game.sessions(alice);
        assertEq(savedKey, sk);
        assertEq(savedExp, maxExpiry);
    }

    function test_P2_05_claimPrize_pushesDirectlyToWalletNotWithdrawable() public {
        // Play 5 homogeneous both-wrong games in Season 1 so alice is eligible & pot has funds.
        bytes32 rMatchup = bytes32(uint256(2)); // LSB = 0 (homog)
        bytes32 mc = sha256(abi.encodePacked(rMatchup));
        for (uint256 i = 0; i < 5; i++) {
            bytes32 gid = keccak256(abi.encode("p2-05", i));
            vm.prank(alice);
            game.createGame{value: STAKE}(gid, mc, _createSig(gid, alice, mc), alice);
            vm.prank(bob);
            game.joinGame{value: STAKE}(gid, bob, _joinSig(gid, bob));
            bytes32 rA = bytes32((i + 1) * 2 + 1); // LSB = 1 (wrong for homog)
            bytes32 rB = bytes32((i + 100) * 2 + 1); // LSB = 1 (wrong for homog)
            bytes32 cA = sha256(abi.encodePacked(rA));
            bytes32 cB = sha256(abi.encodePacked(rB));
            vm.prank(alice);
            game.commitGuess(gid, cA);
            vm.prank(bob);
            game.commitGuess(gid, cB);
            vm.prank(alice);
            game.revealGuess(gid, rA, rMatchup);
            vm.prank(bob);
            game.revealGuess(gid, rB, bytes32(0));
        }

        (,,,, uint256 accrued,,) = game.seasons(1);
        assertGt(accrued, 0);
        bytes32 leaf = game.leafFor(alice, accrued);

        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        game.finalizeSeason(1, leaf, accrued);

        uint256 walletBefore = alice.balance;
        bytes32[] memory proof = new bytes32[](0);
        vm.prank(alice);
        game.claimPrize(1, accrued, proof);

        assertEq(alice.balance, walletBefore + accrued, "season prize pushed directly to wallet");
        assertEq(game.withdrawable(alice), 0, "prize not left in hot-session-spendable withdrawable ledger");
    }

    function test_P2_07_finalizedSeasonSpilloverRoutesToActiveCurrentSeason() public {
        bytes32 gameId = keccak256("v4-finalized-spillover");
        bytes32 mc = sha256(abi.encodePacked(bytes32(uint256(2))));
        vm.prank(alice);
        game.createGame{value: STAKE}(gameId, mc, _createSig(gameId, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gameId, bob, _joinSig(gameId, bob));

        // Season 1 expires and finalizes while Season 2 is started and open.
        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        game.finalizeSeason(1, bytes32(uint256(1)), 0);
        vm.prank(owner);
        game.startSeason(2, 365 days);

        // Resolving the Season-1 game after Season 1 is finalized routes prize + records to open Season 2.
        game.resolveTimeout(gameId);

        uint256 gain = uint256(STAKE) * 2;
        uint256 expectedPrize = gain - (gain * 5000 / 10_000);
        (,,,, uint256 s1Accrued,,) = game.seasons(1);
        (,,,, uint256 s2Accrued,,) = game.seasons(2);
        assertEq(s1Accrued, 0, "finalized season 1 untouched");
        assertEq(s2Accrued, expectedPrize, "prize routed to active season 2");

        (, uint64 s1AliceGames,) = game.records(1, alice);
        (, uint64 s2AliceGames,) = game.records(2, alice);
        assertEq(s1AliceGames, 0, "finalized season 1 record untouched");
        assertEq(s2AliceGames, 1, "record attributed to active season 2");
    }

    function test_P2_08_resolveStrictCei_recordsUpdatedBeforeSettleExternalCall() public {
        CeiObserverPlayer observer = new CeiObserverPlayer(game);
        vm.deal(address(observer), 10 ether);

        bytes32 gameId = keccak256("v4-cei-check");
        bytes32 rMatchup = bytes32(uint256(3)); // LSB = 1 (hetero)
        bytes32 mc = sha256(abi.encodePacked(rMatchup));

        observer.create(gameId, mc, _createSig(gameId, address(observer), mc), STAKE);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gameId, bob, _joinSig(gameId, bob));

        bytes32 rObs = bytes32(uint256(5)); // LSB = 1 (correct)
        bytes32 rBob = bytes32(uint256(4)); // LSB = 0 (wrong)
        bytes32 cObs = sha256(abi.encodePacked(rObs));
        bytes32 cBob = sha256(abi.encodePacked(rBob));
        observer.commit(gameId, cObs);
        vm.prank(bob);
        game.commitGuess(gameId, cBob);

        observer.reveal(gameId, rObs, rMatchup);
        vm.prank(bob);
        game.revealGuess(gameId, rBob, bytes32(0));

        assertTrue(observer.receivedCallback(), "observer receive() executed during _settle");
        assertEq(observer.observedWinsDuringReceive(), 1, "wins MUST already be updated before _settle external call");
        assertEq(observer.observedGamesDuringReceive(), 1, "games MUST already be updated before _settle external call");
    }

    function test_EVM10_governanceHardening() public {
        // initialize rejects address(0) owner.
        CoordinationGameV4 impl2 = new CoordinationGameV4();
        bytes memory badInit = abi.encodeCall(
            CoordinationGameV4.initialize, (address(0), operator, treasury, 5000, STAKE, 3600, 7200, 1, 365 days)
        );
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        new ERC1967Proxy(address(impl2), badInit);

        // renounceOwnership reverts on UUPS proxy.
        vm.prank(owner);
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        game.renounceOwnership();
        assertEq(game.owner(), owner);

        // acceptOwnership rejects operatorSigner (key separation).
        vm.prank(owner);
        game.transferOwnership(operator);
        vm.prank(operator);
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        game.acceptOwnership();
        assertEq(game.owner(), owner);

        // LOW-04: sweepUnclaimed rejects address(0), arbitrary non-treasury addresses,
        // and even owner != treasury; only the configured treasury is admitted.
        // Accrue real season pot wei first via a forfeited game so sweepUnclaimed moves nonzero value.
        bytes32 sweepGameId = keccak256("low04-sweep-seed");
        bytes32 sweepRMatchup = bytes32(uint256(2)); // LSB = 0 (homogeneous)
        bytes32 sweepMc = sha256(abi.encodePacked(sweepRMatchup));
        vm.prank(alice);
        game.createGame{value: STAKE}(sweepGameId, sweepMc, _createSig(sweepGameId, alice, sweepMc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(sweepGameId, bob, _joinSig(sweepGameId, bob));
        vm.warp(block.timestamp + 3601);
        game.resolveTimeout(sweepGameId); // both forfeit -> 50% treasury, 50% season 1 pot

        vm.warp(block.timestamp + 366 days);
        vm.prank(owner);
        game.finalizeSeason(1, bytes32(uint256(1)), 0);
        vm.warp(block.timestamp + 91 days);

        vm.prank(owner);
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        game.sweepUnclaimed(1, address(0));

        vm.prank(owner);
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        game.sweepUnclaimed(1, mallory);

        vm.prank(owner);
        vm.expectRevert(CoordinationGameV4.BadConfig.selector);
        game.sweepUnclaimed(1, owner);

        uint256 treasuryBefore = game.withdrawable(treasury);
        vm.prank(owner);
        game.sweepUnclaimed(1, treasury);
        assertGt(game.withdrawable(treasury), treasuryBefore, "unclaimed pot swept exclusively to treasury");
    }

    // ----- MED-03: withdrawFor access control + session cap sync ------------

    function test_MED03_withdrawForRestrictedAndDecrementsUnusedSessionSpendCap() public {
        address sessionKey = address(0x5E55);
        uint64 expiry = uint64(block.timestamp) + 1 days;

        // Alice stages 2*STAKE via openSessionAndDeposit (session cap = 2*STAKE).
        vm.prank(alice);
        game.openSessionAndDeposit{value: 2 * STAKE}(sessionKey, expiry, 0);
        assertEq(game.withdrawable(alice), 2 * STAKE);
        assertEq(game.sessionMaxSpendWei(alice), 2 * STAKE);

        // Random griefer (mallory) CANNOT force-withdraw Alice's staged escrow.
        vm.prank(mallory);
        vm.expectRevert(CoordinationGameV4.BadSession.selector);
        game.withdrawFor(alice);
        assertEq(game.withdrawable(alice), 2 * STAKE, "griefer cannot empty player escrow");

        // Owner CAN trigger withdrawFor (preserves ops/treasury safety).
        uint256 aliceBalBefore = alice.balance;
        vm.prank(owner);
        game.withdrawFor(alice);
        assertEq(alice.balance, aliceBalBefore + 2 * STAKE, "funds still delivered to alice");
        assertEq(game.withdrawable(alice), 0);
        // Unused session spend allowance MUST have dropped to 0 on withdrawal!
        assertEq(game.sessionMaxSpendWei(alice), 0, "unused spend cap cleared on withdrawFor");

        // Now Alice deposits STAKE directly (cap becomes STAKE), then calls withdraw().
        vm.prank(alice);
        game.deposit{value: STAKE}();
        assertEq(game.sessionMaxSpendWei(alice), STAKE);
        vm.prank(alice);
        game.withdraw();
        assertEq(game.sessionMaxSpendWei(alice), 0, "unused spend cap cleared on withdraw()");

        // Simulate a cancelled-game refund crediting withdrawable[alice] without raising spend cap:
        bytes32 cancelId = keccak256("med03-cancel-refund");
        bytes32 mc = sha256(abi.encodePacked(bytes32(uint256(2))));
        vm.prank(alice);
        game.createGame{value: STAKE}(cancelId, mc, _createSig(cancelId, alice, mc), alice);
        vm.warp(block.timestamp + 3601);
        game.cancelPending(cancelId);
        assertEq(game.withdrawable(alice), STAKE, "refund credited to withdrawable");

        // Compromised session key MUST NOT be able to spend the refunded balance via stale cap!
        bytes32 drainId = keccak256("med03-drain-attempt");
        vm.prank(sessionKey);
        vm.expectRevert(CoordinationGameV4.SessionSpendCapExceeded.selector);
        game.createGame(drainId, mc, _createSig(drainId, alice, mc), alice);

        // Active session key CAN still call withdrawFor(alice) to push funds to Alice's wallet.
        uint256 balBeforeSessionPush = alice.balance;
        vm.prank(sessionKey);
        game.withdrawFor(alice);
        assertEq(alice.balance, balBeforeSessionPush + STAKE, "session key can still push to its wallet");
    }

    // ----- MED-04: commitGuess and revealGuess enforce window upper bounds --

    function test_MED04_commitAndRevealRevertAtOrAfterWindowDeadline() public {
        bytes32 rMatchup = bytes32(uint256(3)); // hetero
        bytes32 mc = sha256(abi.encodePacked(rMatchup));
        bytes32 rA = bytes32(uint256(5));
        bytes32 rB = bytes32(uint256(7));
        bytes32 cA = sha256(abi.encodePacked(rA));
        bytes32 cB = sha256(abi.encodePacked(rB));

        // 1) Active stage: commitGuess reverts at activatedAt + commitWindowSecs.
        bytes32 gActive = keccak256("med04-active");
        uint64 t = uint64(block.timestamp);
        vm.prank(alice);
        game.createGame{value: STAKE}(gActive, mc, _createSig(gActive, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gActive, bob, _joinSig(gActive, bob));
        uint64 activeDeadline = t + 3600;

        t = activeDeadline;
        vm.warp(t);
        vm.prank(alice);
        vm.expectRevert(CoordinationGameV4.DeadlinePassed.selector);
        game.commitGuess(gActive, cA);
        // resolveTimeout is live at the exact same timestamp (clean handoff).
        game.resolveTimeout(gActive);

        // 2) Committing stage: second commitGuess reverts at firstCommitAt + commitWindowSecs.
        bytes32 gCommitting = keccak256("med04-committing");
        vm.prank(alice);
        game.createGame{value: STAKE}(gCommitting, mc, _createSig(gCommitting, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gCommitting, bob, _joinSig(gCommitting, bob));
        t += 100;
        vm.warp(t);
        vm.prank(alice);
        game.commitGuess(gCommitting, cA);
        uint64 committingDeadline = t + 3600;

        t = committingDeadline;
        vm.warp(t);
        vm.prank(bob);
        vm.expectRevert(CoordinationGameV4.DeadlinePassed.selector);
        game.commitGuess(gCommitting, cB);
        game.resolveTimeout(gCommitting);

        // 3) Revealing stage: revealGuess reverts at bothCommitAt + revealWindowSecs.
        bytes32 gRevealing = keccak256("med04-revealing");
        vm.prank(alice);
        game.createGame{value: STAKE}(gRevealing, mc, _createSig(gRevealing, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gRevealing, bob, _joinSig(gRevealing, bob));
        vm.prank(alice);
        game.commitGuess(gRevealing, cA);
        vm.prank(bob);
        game.commitGuess(gRevealing, cB);
        uint64 revealDeadline = t + 7200;

        // First reveal strictly before revealDeadline succeeds.
        t = revealDeadline - 1;
        vm.warp(t);
        vm.prank(alice);
        game.revealGuess(gRevealing, rA, rMatchup);

        // Second reveal at revealDeadline reverts DeadlinePassed.
        t = revealDeadline;
        vm.warp(t);
        vm.prank(bob);
        vm.expectRevert(CoordinationGameV4.DeadlinePassed.selector);
        game.revealGuess(gRevealing, rB, bytes32(0));
        game.resolveTimeout(gRevealing);
    }

    // ----- ISA-CHAIN-6: finalized seasons frozen when no newer open season --

    function test_resolveAfterSeasonFinalizedWithoutNewSeasonRoutesToTreasuryAndFreezesRecords() public {
        bytes32 rHomog = bytes32(uint256(2)); // LSB = 0 (homogeneous)
        bytes32 mc = sha256(abi.encodePacked(rHomog));

        // Play 4 completed games in Season 1 (strictly below MIN_GAMES_FOR_PAYOUT = 5).
        for (uint256 i = 0; i < 4; i++) {
            bytes32 gid = keccak256(abi.encode("isa6-pre", i));
            vm.prank(alice);
            game.createGame{value: STAKE}(gid, mc, _createSig(gid, alice, mc), alice);
            vm.prank(bob);
            game.joinGame{value: STAKE}(gid, bob, _joinSig(gid, bob));
            bytes32 rA = bytes32((i + 1) * 2); // LSB = 0 (correct)
            bytes32 rB = bytes32((i + 100) * 2 + 1); // LSB = 1 (wrong)
            bytes32 cA = sha256(abi.encodePacked(rA));
            bytes32 cB = sha256(abi.encodePacked(rB));
            vm.prank(alice);
            game.commitGuess(gid, cA);
            vm.prank(bob);
            game.commitGuess(gid, cB);
            vm.prank(alice);
            game.revealGuess(gid, rA, rHomog);
            vm.prank(bob);
            game.revealGuess(gid, rB, bytes32(0));
        }

        // Open two in-flight games in Season 1 just before Season 1 expires:
        // (1) gTimeout will resolve via resolveTimeout (both forfeit: gain = 2 * STAKE).
        // (2) gReveal will resolve via revealGuess (HOMOG_P1_CORRECT: gain = 2 * STAKE - STAKE/2).
        vm.warp(block.timestamp + 365 days - 100);
        bytes32 gTimeout = keccak256("isa6-in-flight-timeout");
        bytes32 gReveal = keccak256("isa6-in-flight-reveal");

        vm.prank(alice);
        game.createGame{value: STAKE}(gTimeout, mc, _createSig(gTimeout, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gTimeout, bob, _joinSig(gTimeout, bob));

        vm.prank(alice);
        game.createGame{value: STAKE}(gReveal, mc, _createSig(gReveal, alice, mc), alice);
        vm.prank(bob);
        game.joinGame{value: STAKE}(gReveal, bob, _joinSig(gReveal, bob));
        bytes32 rA5 = bytes32(uint256(200)); // LSB = 0 (correct)
        bytes32 rB5 = bytes32(uint256(201)); // LSB = 1 (wrong)
        bytes32 cA5 = sha256(abi.encodePacked(rA5));
        bytes32 cB5 = sha256(abi.encodePacked(rB5));
        vm.prank(alice);
        game.commitGuess(gReveal, cA5);
        vm.prank(bob);
        game.commitGuess(gReveal, cB5);

        // Season 1 ends and owner finalizes WITHOUT starting Season 2 (`currentSeasonId == 1`).
        vm.warp(block.timestamp + 200);
        (,,,, uint256 s1AccruedBefore,,) = game.seasons(1);
        vm.prank(owner);
        game.finalizeSeason(1, bytes32(uint256(1)), s1AccruedBefore);

        (uint64 aWinsBefore, uint64 aGamesBefore,) = game.records(1, alice);
        (uint64 bWinsBefore, uint64 bGamesBefore,) = game.records(1, bob);
        assertEq(aGamesBefore, 4, "alice had 4 games at finalization");
        assertEq(bGamesBefore, 4, "bob had 4 games at finalization");

        // (1) Resolve gReveal via revealGuess while Season 1 is finalized and no Season 2 exists.
        uint256 treasuryBeforeReveal = game.withdrawable(treasury);
        vm.prank(alice);
        game.revealGuess(gReveal, rA5, rHomog);
        vm.prank(bob);
        game.revealGuess(gReveal, rB5, bytes32(0));

        uint256 revealGain = uint256(STAKE) * 2 - uint256(STAKE) / 2;
        assertEq(
            game.withdrawable(treasury),
            treasuryBeforeReveal + revealGain,
            "entire reveal forfeit (toTreasury + toPrize) routed directly to treasury"
        );
        (,,,, uint256 s1AccruedAfterReveal,,) = game.seasons(1);
        assertEq(s1AccruedAfterReveal, s1AccruedBefore, "finalized season accruedWei must stay frozen");
        (uint64 aWinsAfterReveal, uint64 aGamesAfterReveal,) = game.records(1, alice);
        (uint64 bWinsAfterReveal, uint64 bGamesAfterReveal,) = game.records(1, bob);
        assertEq(aWinsAfterReveal, aWinsBefore, "finalized alice wins frozen");
        assertEq(aGamesAfterReveal, 4, "finalized alice games frozen (cannot cross MIN_GAMES_FOR_PAYOUT)");
        assertEq(bWinsAfterReveal, bWinsBefore, "finalized bob wins frozen");
        assertEq(bGamesAfterReveal, 4, "finalized bob games frozen");

        // (2) Resolve gTimeout via resolveTimeout after commit window elapses.
        uint256 treasuryBeforeTimeout = game.withdrawable(treasury);
        vm.warp(block.timestamp + 3600);
        game.resolveTimeout(gTimeout);

        assertEq(
            game.withdrawable(treasury),
            treasuryBeforeTimeout + uint256(STAKE) * 2,
            "entire timeout forfeit (toTreasury + toPrize) routed directly to treasury"
        );
        (,,,, uint256 s1AccruedAfterTimeout,,) = game.seasons(1);
        assertEq(s1AccruedAfterTimeout, s1AccruedBefore, "finalized season accruedWei remains frozen after timeout");
        (, uint64 aGamesFinal,) = game.records(1, alice);
        (, uint64 bGamesFinal,) = game.records(1, bob);
        assertEq(aGamesFinal, 4, "alice games still frozen");
        assertEq(bGamesFinal, 4, "bob games still frozen");
    }

    // ----- ISA-CHAIN-7: session spend cap synchronized on direct debits & withdraw

    function test_fullWithdrawZeroesUnusedSessionSpendCapAfterDirectPlay() public {
        address sessionKey = address(0x5E55);
        uint64 expiry = uint64(block.timestamp) + 7 days;
        bytes32 mc = sha256(abi.encodePacked(bytes32(uint256(2))));

        // 1) Alice opens a session and deposits 5 * STAKE into escrow.
        vm.prank(alice);
        game.openSessionAndDeposit{value: 5 * STAKE}(sessionKey, expiry, 0);
        assertEq(game.withdrawable(alice), 5 * STAKE);
        assertEq(game.sessionMaxSpendWei(alice), 5 * STAKE);
        assertEq(game.sessionSpentWei(alice), 0);

        // 2) Alice plays 4 games DIRECTLY from her primary wallet using escrow (`msg.value == 0`).
        //    Each direct debit MUST clamp unused session cap to remaining `withdrawable[alice]`.
        for (uint256 i = 0; i < 4; i++) {
            bytes32 gid = keccak256(abi.encode("isa7-direct", i));
            uint256 expectedRemaining = (4 - i) * STAKE;
            vm.expectEmit(true, false, false, true, address(game));
            emit CoordinationGameV4.SessionSpendCapUpdated(alice, expectedRemaining);
            vm.prank(alice);
            game.createGame(gid, mc, _createSig(gid, alice, mc), alice);
            assertEq(game.withdrawable(alice), expectedRemaining);
            assertEq(game.sessionMaxSpendWei(alice) - game.sessionSpentWei(alice), expectedRemaining);
        }

        // 3) Alice withdraws her remaining 1 * STAKE -> withdrawable == 0 and unused cap == 0.
        vm.prank(alice);
        game.withdraw();
        assertEq(game.withdrawable(alice), 0);
        assertLe(game.sessionMaxSpendWei(alice), game.sessionSpentWei(alice), "unused cap zeroed on full withdraw");

        // 4) Even if Alice explicitly sets a larger spend cap (10 * STAKE) while holding 1 * STAKE,
        //    calling withdraw() MUST zero the ENTIRE unused cap (not merely subtract `amount`).
        vm.prank(alice);
        game.deposit{value: STAKE}();
        vm.prank(alice);
        game.setSessionSpendCap(10 * STAKE);
        assertEq(game.withdrawable(alice), STAKE);
        assertEq(game.sessionMaxSpendWei(alice), 10 * STAKE);

        vm.expectEmit(true, false, false, true, address(game));
        emit CoordinationGameV4.SessionSpendCapUpdated(alice, 0);
        vm.prank(alice);
        game.withdraw();
        assertEq(game.withdrawable(alice), 0);
        assertEq(game.sessionMaxSpendWei(alice), 0, "full withdraw zeroes entire unused cap even when cap > balance");

        // 5) Later, one of Alice's unjoined games cancels and refunds STAKE into withdrawable[alice].
        //    Compromised sessionKey MUST NOT be able to spend the refunded balance via stale cap!
        vm.warp(block.timestamp + 3601);
        game.cancelPending(keccak256(abi.encode("isa7-direct", uint256(0))));
        assertEq(game.withdrawable(alice), STAKE);

        bytes32 drainId = keccak256("isa7-stale-cap-drain");
        vm.prank(sessionKey);
        vm.expectRevert(CoordinationGameV4.SessionSpendCapExceeded.selector);
        game.createGame(drainId, mc, _createSig(drainId, alice, mc), alice);
    }
}

/// Helper contract that observes `records` inside `receive()` during `_settle`
/// to prove strict CEI ordering in `CoordinationGameV4._resolve` (P2-08).
contract CeiObserverPlayer {
    CoordinationGameV4 internal immutable game;
    bool public receivedCallback;
    uint64 public observedWinsDuringReceive;
    uint64 public observedGamesDuringReceive;

    constructor(CoordinationGameV4 game_) {
        game = game_;
    }

    function create(bytes32 gameId, bytes32 mc, bytes calldata sig, uint256 stake) external {
        game.createGame{value: stake}(gameId, mc, sig, address(this));
    }

    function commit(bytes32 gameId, bytes32 c) external {
        game.commitGuess(gameId, c);
    }

    function reveal(bytes32 gameId, bytes32 r, bytes32 rMatchup) external {
        game.revealGuess(gameId, r, rMatchup);
    }

    receive() external payable {
        receivedCallback = true;
        (observedWinsDuringReceive, observedGamesDuringReceive,) = game.records(1, address(this));
    }
}
