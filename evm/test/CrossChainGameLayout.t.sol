// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";
import {CertLib} from "../src/CertLib.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @dev Subclass probe that appends a single sentinel slot immediately after
///      `CrossChainGame.__gap`. If any base contract or `CrossChainGame` grows
///      without a matching `__gap` decrement (or if `__gap` is mis-sized),
///      `sentinel` shifts away from slot 63 and `test_gapBoundaryAndTotalFootprintIsPreserved`
///      fails immediately.
contract CrossChainGameLayoutSentinel is CrossChainGame {
    uint256 public sentinel;

    function setSentinel(uint256 v) external {
        sentinel = v;
    }
}

/// @title Storage layout pin for the CrossChainGame UUPS proxy (CHAIN-7)
///
/// @notice Pins EVERY inherited and local storage slot via raw `vm.load` /
///         `vm.store` assertions so any accidental base-class expansion, slot
///         unpacking, reordering, or `__gap` miscalculation fails CI loudly
///         before a Mainnet UUPS upgrade can corrupt live escrows or float.
///
///   slot 0   _owner                               Ownable                (offset 0, 20B)
///   slot 1   _pendingOwner                        Ownable2Step           (offset 0, 20B)
///   slot 2   withdrawable                         PullPayment            (mapping, NO __gap)
///   slot 3   _paused                              Pausable               (offset 0, 1B)
///   slot 3   _authorizedSigner                    AttesterGated          (offset 1, 20B, packed)
///   slot 4   chainTag                             ChainTaggedUpgradeable (offset 0, 32B)
///   slot 5   matches                              CrossChainGame         (mapping)
///   slot 6   poolFree                             CrossChainGame         (uint256)
///   slot 7   poolLocked                           CrossChainGame         (uint256)
///   slot 8   prizePoolWei                         CrossChainGame         (uint256)
///   slot 9   treasury (20B) + treasurySplitBps (2B)                      (packed)
///   slot 10  stakeWei (16B) + maxTrancheWei (16B)                        (packed)
///   slot 11  maxClaimWindowSecs (4B) + skewMarginSecs (4B) + dailyTrancheCapWei (16B)
///   slot 12  trancheLockedInWindow (16B) + trancheWindowStart (8B)       (packed)
///   slot 13  localEquivocated                     CrossChainGame         (mapping)
///   slot 14  claimExtended (deprecated)           CrossChainGame         (mapping)
///   slot 15  lateMirrorClaim                      CrossChainGame         (mapping)
///   slot 16  mirrorLockClamped                    CrossChainGame         (mapping)
///   slot 17  matchSkewMarginSecs                  CrossChainGame         (mapping)
///   slot 18  matchShortfallWei                    CrossChainGame         (mapping)
///   slot 19  shortfallOwed                        CrossChainGame         (mapping)
///   slot 20  totalShortfallWei                    CrossChainGame         (uint256)
///   slot 21  totalPendingShortfallWei             CrossChainGame         (uint256)
///   slot 22  matchMaxClaimWindowSecs              CrossChainGame         (mapping)
///   slot 23  lockOperator                         CrossChainGame         (address, F-02)
///   slot 24  matchOperatorSigner                  CrossChainGame         (mapping, N1/A2)
///   slot 25  matchMaxTrancheWei                   CrossChainGame         (mapping, A1)
///   slot 26..62  __gap[37]                        CrossChainGame         (37 slots -> total 63)
///   slot 63  (first child slot — verified via CrossChainGameLayoutSentinel)
contract CrossChainGameLayoutTest is Test {
    CrossChainGame internal game;
    CrossChainGame internal impl;

    bytes32 internal constant CHAIN_TAG = keccak256("eip155:84532");
    uint128 internal constant STAKE = 0.0025 ether;
    uint128 internal constant MAX_TRANCHE = 0.005 ether;
    uint128 internal constant DAILY_CAP = 100 ether;
    uint32 internal constant CLAIM_WINDOW = 3600;
    uint32 internal constant SKEW = 900;
    uint16 internal constant SPLIT_BPS = 5000;
    bytes32 internal constant R_MATCHUP = bytes32(uint256(0xE1));

    address internal owner = address(0xA11CE);
    address internal treasury = address(0xCAFE);
    address internal player = address(0xBEEF);

    uint256 internal operatorPk = 0xA11CE1;
    address internal operator;
    uint256 internal localSessionPk = 0xB0B;
    address internal localSession;
    uint256 internal counterSessionPk = 0xCA7;
    address internal counterSession;

    // Pinned storage slots — changing ANY of these is a breaking UUPS layout
    // change requiring a migration plan for every deployed proxy.
    uint256 internal constant SLOT_OWNER = 0;
    uint256 internal constant SLOT_PENDING_OWNER = 1;
    uint256 internal constant SLOT_WITHDRAWABLE = 2;
    uint256 internal constant SLOT_PAUSED_AND_SIGNER = 3;
    uint256 internal constant SLOT_CHAIN_TAG = 4;
    uint256 internal constant SLOT_MATCHES = 5;
    uint256 internal constant SLOT_POOL_FREE = 6;
    uint256 internal constant SLOT_POOL_LOCKED = 7;
    uint256 internal constant SLOT_PRIZE_POOL = 8;
    uint256 internal constant SLOT_TREASURY_AND_SPLIT = 9;
    uint256 internal constant SLOT_STAKE_AND_MAX_TRANCHE = 10;
    uint256 internal constant SLOT_WINDOWS_AND_DAILY_CAP = 11;
    uint256 internal constant SLOT_TRANCHE_WINDOW = 12;
    uint256 internal constant SLOT_LOCAL_EQUIVOCATED = 13;
    uint256 internal constant SLOT_CLAIM_EXTENDED = 14;
    uint256 internal constant SLOT_LATE_MIRROR_CLAIM = 15;
    uint256 internal constant SLOT_MIRROR_LOCK_CLAMPED = 16;
    uint256 internal constant SLOT_MATCH_SKEW_MARGIN = 17;
    uint256 internal constant SLOT_MATCH_SHORTFALL = 18;
    uint256 internal constant SLOT_SHORTFALL_OWED = 19;
    uint256 internal constant SLOT_TOTAL_SHORTFALL = 20;
    uint256 internal constant SLOT_TOTAL_PENDING_SHORTFALL = 21;
    uint256 internal constant SLOT_MATCH_MAX_CLAIM_WINDOW = 22;
    uint256 internal constant SLOT_LOCK_OPERATOR = 23;
    uint256 internal constant SLOT_MATCH_OPERATOR_SIGNER = 24;
    uint256 internal constant SLOT_MATCH_MAX_TRANCHE = 25;
    uint256 internal constant SLOT_GAP_START = 26;
    uint256 internal constant SLOT_GAP_LENGTH = 37;
    uint256 internal constant SLOT_CHILD_SENTINEL = 63;

    // OpenZeppelin ERC-7201 Initializable slot:
    // keccak256(abi.encode(uint256(keccak256("openzeppelin.storage.Initializable")) - 1)) & ~bytes32(uint256(0xff))
    bytes32 internal constant INITIALIZABLE_STORAGE_SLOT =
        0xf0c57e16840df040f15088dc2f81fe391c3923bec73e23a9662efc9c229c6a00;

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        operator = vm.addr(operatorPk);
        localSession = vm.addr(localSessionPk);
        counterSession = vm.addr(counterSessionPk);

        impl = new CrossChainGame();
        bytes memory init = abi.encodeCall(
            CrossChainGame.initialize,
            (CHAIN_TAG, owner, operator, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW)
        );
        game = CrossChainGame(payable(address(new ERC1967Proxy(address(impl), init))));
        vm.deal(owner, 100 ether);
        vm.deal(player, 10 ether);
    }

    function _slot(address target, uint256 s) internal view returns (bytes32) {
        return vm.load(target, bytes32(s));
    }

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _cert(bytes32 matchId, uint128 tranche, uint64 quoteTs, uint64 matchDeadline, uint32 claimWindow)
        internal
        view
        returns (CertLib.MatchLiveCert memory)
    {
        return CertLib.MatchLiveCert({
            matchId: matchId,
            tournamentId: 1,
            matchupCommitment: sha256(abi.encodePacked(R_MATCHUP)),
            legA: CertLib.Leg({
                chainTag: keccak256("solana:devnet"),
                contractId: keccak256("solana-program"),
                player: keccak256("solana-player"),
                sessionKey: counterSession,
                stake: 0.05 ether,
                tranche: tranche
            }),
            legB: CertLib.Leg({
                chainTag: CHAIN_TAG,
                contractId: bytes32(uint256(uint160(address(game)))),
                player: bytes32(uint256(uint160(player))),
                sessionKey: localSession,
                stake: STAKE,
                tranche: tranche
            }),
            quoteTimestamp: quoteTs,
            quoteMaxAgeSecs: 300,
            matchDeadline: matchDeadline,
            claimWindowSecs: claimWindow,
            aIsP1: 0
        });
    }

    function test_inheritedBaseSlotsAreAnchored() public {
        // Slot 0: Ownable._owner
        assertEq(address(uint160(uint256(_slot(address(game), SLOT_OWNER)))), owner, "owner must stay at slot 0");

        // Slot 1: Ownable2Step._pendingOwner
        assertEq(uint256(_slot(address(game), SLOT_PENDING_OWNER)), 0, "pendingOwner starts 0 at slot 1");
        address nextOwner = address(0x123456);
        vm.prank(owner);
        game.transferOwnership(nextOwner);
        assertEq(
            address(uint160(uint256(_slot(address(game), SLOT_PENDING_OWNER)))),
            nextOwner,
            "pendingOwner must stay at slot 1"
        );

        // Slot 2: PullPayment.withdrawable (no __gap beneath PullPayment)
        bytes32 withdrawEntry = keccak256(abi.encode(player, SLOT_WITHDRAWABLE));
        vm.store(address(game), withdrawEntry, bytes32(uint256(987_654)));
        assertEq(game.withdrawable(player), 987_654, "withdrawable must stay at slot 2");

        // Slot 3: Pausable._paused (byte 0) + AttesterGated._authorizedSigner (bytes 1..20)
        bytes32 packed3 = _slot(address(game), SLOT_PAUSED_AND_SIGNER);
        assertEq(uint256(packed3) & 0xff, 0, "_paused low byte must be false at slot 3");
        assertEq(address(uint160(uint256(packed3) >> 8)), operator, "_authorizedSigner must pack at slot 3 offset 1");

        vm.prank(owner);
        game.pause();
        bytes32 packed3Paused = _slot(address(game), SLOT_PAUSED_AND_SIGNER);
        assertEq(uint256(packed3Paused) & 0xff, 1, "_paused must flip low byte of slot 3");
        assertEq(
            address(uint160(uint256(packed3Paused) >> 8)), operator, "_authorizedSigner unaffected by pause at slot 3"
        );

        // Slot 4: ChainTaggedUpgradeable.chainTag
        assertEq(_slot(address(game), SLOT_CHAIN_TAG), CHAIN_TAG, "chainTag must stay at slot 4");

        // ERC-7201 Initializable slot records version 1
        assertEq(uint64(uint256(vm.load(address(game), INITIALIZABLE_STORAGE_SLOT))), 1, "proxy initialized == 1");
    }

    function test_coreAccountingAndConfigSlotsAreAnchored() public {
        // Slot 5: matches mapping (poke Status.Locked = 2 into first word of Match struct)
        bytes32 probeMatchId = keccak256("layout-match-slot-5");
        bytes32 matchEntry = keccak256(abi.encode(probeMatchId, SLOT_MATCHES));
        vm.store(address(game), matchEntry, bytes32(uint256(2)));
        (CrossChainGame.Status status,,,,,,,,,,,,,,,,) = game.matches(probeMatchId);
        assertEq(uint8(status), uint8(CrossChainGame.Status.Locked), "matches must stay at slot 5");

        // Slot 6: poolFree
        vm.prank(owner);
        game.poolDeposit{value: 3 ether}();
        assertEq(uint256(_slot(address(game), SLOT_POOL_FREE)), 3 ether, "poolFree must stay at slot 6");

        // Slot 7: poolLocked
        vm.store(address(game), bytes32(SLOT_POOL_LOCKED), bytes32(uint256(1.25 ether)));
        assertEq(game.poolLocked(), 1.25 ether, "poolLocked must stay at slot 7");

        // Slot 8: prizePoolWei
        vm.store(address(game), bytes32(SLOT_PRIZE_POOL), bytes32(uint256(0.5 ether)));
        assertEq(game.prizePoolWei(), 0.5 ether, "prizePoolWei must stay at slot 8");

        // Slot 9: treasury (offset 0, 20B) + treasurySplitBps (offset 20, 2B)
        bytes32 packed9 = _slot(address(game), SLOT_TREASURY_AND_SPLIT);
        assertEq(address(uint160(uint256(packed9))), treasury, "treasury must stay at slot 9 offset 0");
        assertEq(uint16(uint256(packed9) >> 160), SPLIT_BPS, "treasurySplitBps must stay at slot 9 offset 20");

        // Slot 10: stakeWei (offset 0, 16B) + maxTrancheWei (offset 16, 16B)
        bytes32 packed10 = _slot(address(game), SLOT_STAKE_AND_MAX_TRANCHE);
        assertEq(uint128(uint256(packed10)), STAKE, "stakeWei must stay at slot 10 offset 0");
        assertEq(uint128(uint256(packed10) >> 128), MAX_TRANCHE, "maxTrancheWei must stay at slot 10 offset 16");

        // Slot 11: maxClaimWindowSecs (offset 0, 4B) + skewMarginSecs (offset 4, 4B) + dailyTrancheCapWei (offset 8, 16B)
        bytes32 packed11 = _slot(address(game), SLOT_WINDOWS_AND_DAILY_CAP);
        assertEq(uint32(uint256(packed11)), CLAIM_WINDOW, "maxClaimWindowSecs must stay at slot 11 offset 0");
        assertEq(uint32(uint256(packed11) >> 32), SKEW, "skewMarginSecs must stay at slot 11 offset 4");
        assertEq(uint128(uint256(packed11) >> 64), DAILY_CAP, "dailyTrancheCapWei must stay at slot 11 offset 8");

        // Slot 12: trancheLockedInWindow (offset 0, 16B) + trancheWindowStart (offset 16, 8B)
        uint256 packed12Val = uint256(0.004 ether) | (uint256(1_765_000_123) << 128);
        vm.store(address(game), bytes32(SLOT_TRANCHE_WINDOW), bytes32(packed12Val));
        assertEq(game.trancheLockedInWindow(), 0.004 ether, "trancheLockedInWindow must stay at slot 12 offset 0");
        assertEq(game.trancheWindowStart(), 1_765_000_123, "trancheWindowStart must stay at slot 12 offset 16");
    }

    function test_appendedMappingsAndShortfallSlotsAreAnchored() public {
        bytes32 id = keccak256("layout-appended-probe");

        // Slot 13: localEquivocated
        vm.store(address(game), keccak256(abi.encode(id, SLOT_LOCAL_EQUIVOCATED)), bytes32(uint256(1)));
        assertTrue(game.localEquivocated(id), "localEquivocated must stay at slot 13");

        // Slot 14: claimExtended (deprecated, must remain anchored)
        vm.store(address(game), keccak256(abi.encode(id, SLOT_CLAIM_EXTENDED)), bytes32(uint256(1)));
        assertTrue(game.claimExtended(id), "claimExtended must stay at slot 14");

        // Slot 15: lateMirrorClaim
        vm.store(address(game), keccak256(abi.encode(id, SLOT_LATE_MIRROR_CLAIM)), bytes32(uint256(1)));
        assertTrue(game.lateMirrorClaim(id), "lateMirrorClaim must stay at slot 15");

        // Slot 16: mirrorLockClamped
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MIRROR_LOCK_CLAMPED)), bytes32(uint256(1)));
        assertTrue(game.mirrorLockClamped(id), "mirrorLockClamped must stay at slot 16");

        // Slot 17: matchSkewMarginSecs
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_SKEW_MARGIN)), bytes32(uint256(1234)));
        assertEq(game.matchSkewMarginSecs(id), 1234, "matchSkewMarginSecs must stay at slot 17");

        // Slot 18: matchShortfallWei
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_SHORTFALL)), bytes32(uint256(5678)));
        assertEq(game.matchShortfallWei(id), 5678, "matchShortfallWei must stay at slot 18");

        // Slot 19: shortfallOwed
        vm.store(address(game), keccak256(abi.encode(player, SLOT_SHORTFALL_OWED)), bytes32(uint256(9012)));
        assertEq(game.shortfallOwed(player), 9012, "shortfallOwed must stay at slot 19");

        // Slot 20: totalShortfallWei
        vm.store(address(game), bytes32(SLOT_TOTAL_SHORTFALL), bytes32(uint256(3456)));
        assertEq(game.totalShortfallWei(), 3456, "totalShortfallWei must stay at slot 20");

        // Slot 21: totalPendingShortfallWei (CHAIN-3)
        vm.store(address(game), bytes32(SLOT_TOTAL_PENDING_SHORTFALL), bytes32(uint256(7890)));
        assertEq(game.totalPendingShortfallWei(), 7890, "totalPendingShortfallWei must stay at slot 21");

        // Slot 22: matchMaxClaimWindowSecs (CHAIN-4)
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_MAX_CLAIM_WINDOW)), bytes32(uint256(7200)));
        assertEq(game.matchMaxClaimWindowSecs(id), 7200, "matchMaxClaimWindowSecs must stay at slot 22");

        // Slot 23: lockOperator (F-02)
        address lockOp = address(0x10CC09);
        vm.prank(owner);
        game.setLockOperator(lockOp);
        assertEq(
            address(uint160(uint256(_slot(address(game), SLOT_LOCK_OPERATOR)))),
            lockOp,
            "lockOperator must stay at slot 23"
        );
        assertEq(game.lockOperator(), lockOp, "lockOperator getter must read slot 23");

        // Slot 24: matchOperatorSigner (N1 / A2)
        address snapSigner = address(0x5160E2);
        vm.store(
            address(game), keccak256(abi.encode(id, SLOT_MATCH_OPERATOR_SIGNER)), bytes32(uint256(uint160(snapSigner)))
        );
        assertEq(game.matchOperatorSigner(id), snapSigner, "matchOperatorSigner must stay at slot 24");

        // Slot 25: matchMaxTrancheWei (A1)
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_MAX_TRANCHE)), bytes32(uint256(0.0042 ether)));
        assertEq(game.matchMaxTrancheWei(id), 0.0042 ether, "matchMaxTrancheWei must stay at slot 25");
    }

    function test_gapBoundaryAndTotalFootprintIsPreserved() public {
        // Every slot in __gap (26..62) must remain untouched 0 after initialize + poolDeposit + setLockOperator + createMatch.
        address lockOp = address(0x10CC09);
        vm.startPrank(owner);
        game.poolDeposit{value: 1 ether}();
        game.setLockOperator(lockOp);
        vm.stopPrank();
        assertEq(
            address(uint160(uint256(_slot(address(game), SLOT_LOCK_OPERATOR)))),
            lockOp,
            "setLockOperator writes exact slot 23"
        );

        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fd = nowTs + 1 days;
        uint64 md = nowTs + 2 days;
        bytes32 id = keccak256("layout-create-match-snapshots");
        bytes32 createDigest = keccak256(
            abi.encode(vm.getChainId(), address(game), id, player, localSession, counterSession, true, fd, md)
        );
        vm.prank(player);
        game.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, _sign(operatorPk, createDigest));
        assertEq(
            address(uint160(uint256(vm.load(address(game), keccak256(abi.encode(id, SLOT_MATCH_OPERATOR_SIGNER)))))),
            operator,
            "createMatch writes matchOperatorSigner at exact slot 24"
        );
        assertEq(
            uint128(uint256(vm.load(address(game), keccak256(abi.encode(id, SLOT_MATCH_MAX_TRANCHE))))),
            MAX_TRANCHE,
            "createMatch writes matchMaxTrancheWei at exact slot 25"
        );

        for (uint256 s = SLOT_GAP_START; s < SLOT_GAP_START + SLOT_GAP_LENGTH; s++) {
            assertEq(uint256(_slot(address(game), s)), 0, "CrossChainGame __gap slot must remain unwritten");
        }

        // Deploy child sentinel through a proxy and prove child storage begins at exact slot 63
        // (proving slots 0..25 + uint256[37] __gap == 63 total slots, identical to pre-upgrade 24 + 39).
        CrossChainGameLayoutSentinel sentinelImpl = new CrossChainGameLayoutSentinel();
        bytes memory init = abi.encodeCall(
            CrossChainGame.initialize,
            (CHAIN_TAG, owner, operator, treasury, SPLIT_BPS, STAKE, MAX_TRANCHE, DAILY_CAP, CLAIM_WINDOW, SKEW)
        );
        CrossChainGameLayoutSentinel proxy =
            CrossChainGameLayoutSentinel(payable(address(new ERC1967Proxy(address(sentinelImpl), init))));

        vm.prank(owner);
        proxy.setLockOperator(lockOp);
        assertEq(
            address(uint160(uint256(_slot(address(proxy), SLOT_LOCK_OPERATOR)))),
            lockOp,
            "sentinel proxy lockOperator must sit at exact slot 23"
        );
        bytes32 proxyDigest = keccak256(
            abi.encode(vm.getChainId(), address(proxy), id, player, localSession, counterSession, true, fd, md)
        );
        vm.prank(player);
        proxy.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, _sign(operatorPk, proxyDigest));
        assertEq(
            address(uint160(uint256(vm.load(address(proxy), keccak256(abi.encode(id, SLOT_MATCH_OPERATOR_SIGNER)))))),
            operator,
            "sentinel proxy matchOperatorSigner must sit at exact slot 24"
        );
        assertEq(
            uint128(uint256(vm.load(address(proxy), keccak256(abi.encode(id, SLOT_MATCH_MAX_TRANCHE))))),
            MAX_TRANCHE,
            "sentinel proxy matchMaxTrancheWei must sit at exact slot 25"
        );
        proxy.setSentinel(0xDEAD_BEEF_CAFE);
        assertEq(
            uint256(_slot(address(proxy), SLOT_CHILD_SENTINEL)),
            0xDEAD_BEEF_CAFE,
            "total CrossChainGame storage footprint must stay pinned at exactly 63 slots"
        );
        // Slot 62 (last word of __gap) must still be 0.
        assertEq(uint256(_slot(address(proxy), SLOT_CHILD_SENTINEL - 1)), 0, "last __gap word at slot 62 must be 0");
    }

    /// @notice Upgrade compatibility (CHAIN-4): a live pre-upgrade Funded match
    ///         whose `matchMaxClaimWindowSecs[id]` (slot 22) and/or
    ///         `matchSkewMarginSecs[id]` (slot 17) are 0 MUST still lock and
    ///         settle cleanly by falling back to live `maxClaimWindowSecs` and
    ///         `skewMarginSecs`.
    function test_preUpgradeFundedMatchWithZeroSnapshotsStillLocksAndSettles() public {
        vm.prank(owner);
        game.poolDeposit{value: 1 ether}();

        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fd = nowTs + 1 days;
        uint64 md = nowTs + 2 days;
        bytes32 id = keccak256("pre-upgrade-funded-match");

        bytes32 createDigest = keccak256(
            abi.encode(vm.getChainId(), address(game), id, player, localSession, counterSession, true, fd, md)
        );
        vm.prank(player);
        game.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, _sign(operatorPk, createDigest));

        // Simulate pre-upgrade state by zeroing slot 22 (matchMaxClaimWindowSecs[id]),
        // slot 17 (matchSkewMarginSecs[id]), slot 24 (matchOperatorSigner[id]), and
        // slot 25 (matchMaxTrancheWei[id]), exactly as on proxies deployed before
        // these mappings existed.
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_MAX_CLAIM_WINDOW)), bytes32(0));
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_SKEW_MARGIN)), bytes32(0));
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_OPERATOR_SIGNER)), bytes32(0));
        vm.store(address(game), keccak256(abi.encode(id, SLOT_MATCH_MAX_TRANCHE)), bytes32(0));
        assertEq(game.matchMaxClaimWindowSecs(id), 0, "simulated pre-upgrade zero matchMaxClaimWindowSecs");
        assertEq(game.matchSkewMarginSecs(id), 0, "simulated pre-upgrade zero matchSkewMarginSecs");
        assertEq(game.matchOperatorSigner(id), address(0), "simulated pre-upgrade zero matchOperatorSigner");
        assertEq(game.matchMaxTrancheWei(id), 0, "simulated pre-upgrade zero matchMaxTrancheWei");

        CertLib.MatchLiveCert memory cert = _cert(id, STAKE, nowTs, md, CLAIM_WINDOW);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        game.lockTranche(cert, _sign(operatorPk, liveDigest));

        (CrossChainGame.Status status,,,,,,,,,,,, uint64 claimEnd,,,, uint64 timeoutOpens) = game.matches(id);
        assertEq(uint8(status), uint8(CrossChainGame.Status.Locked), "pre-upgrade funded match locked");
        assertEq(claimEnd, md + 8 * CLAIM_WINDOW, "claimWindowEnd derived from live fallback");
        assertEq(timeoutOpens, md + 8 * CLAIM_WINDOW + 2 * SKEW, "timeoutOpensAt derived from live fallback");

        // Settle cleanly to completion.
        CertLib.OutcomeCert memory oc = CertLib.OutcomeCert({
            matchId: id,
            matchLiveDigest: liveDigest,
            outcomeKind: CertLib.HETERO_P1_WINS,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: keccak256("t")
        });
        bytes[3] memory liveSigs =
            [_sign(counterSessionPk, liveDigest), _sign(localSessionPk, liveDigest), _sign(operatorPk, liveDigest)];
        bytes32 ocDigest = CertLib.outcomeDigest(oc);
        bytes[3] memory ocSigs =
            [_sign(counterSessionPk, ocDigest), _sign(localSessionPk, ocDigest), _sign(operatorPk, ocDigest)];
        game.settle(cert, oc, liveSigs, ocSigs);

        (CrossChainGame.Status finalStatus,,,,,,,,,,,,,,,,) = game.matches(id);
        assertEq(uint8(finalStatus), uint8(CrossChainGame.Status.Settled), "pre-upgrade match settled");
    }

    /// @notice Upgrade compatibility (CHAIN-3): a pre-upgrade clamped live match
    ///         (`matchShortfallWei[id] > 0` at slot 18, `totalPendingShortfallWei == 0`
    ///         at slot 21) MUST settle and refundTimeout without underflowing
    ///         `totalPendingShortfallWei`.
    function test_preUpgradeClampedMatchWithZeroPendingTotalSettlesWithoutUnderflow() public {
        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fd = nowTs + 1 days;
        uint64 md = nowTs + 2 days;
        bytes32 id = keccak256("pre-upgrade-clamped-match");

        bytes32 createDigest = keccak256(
            abi.encode(vm.getChainId(), address(game), id, player, localSession, counterSession, true, fd, md)
        );
        vm.prank(player);
        game.createMatch{value: STAKE}(id, localSession, counterSession, true, fd, md, _sign(operatorPk, createDigest));

        // Clamp in exclusive mirror window with 0 poolFree via dedicated lockOperator (F-02).
        address lockOp = address(0x10CC09);
        vm.prank(owner);
        game.setLockOperator(lockOp);
        vm.warp(fd - SKEW);
        CertLib.MatchLiveCert memory cert = _cert(id, STAKE, nowTs, md, CLAIM_WINDOW);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        vm.prank(lockOp);
        game.lockTranche(cert, _sign(operatorPk, liveDigest));
        assertEq(game.matchShortfallWei(id), STAKE);
        assertEq(game.totalPendingShortfallWei(), STAKE);

        // Simulate pre-upgrade slot 21 == 0 while slot 18 == STAKE.
        vm.store(address(game), bytes32(SLOT_TOTAL_PENDING_SHORTFALL), bytes32(0));
        assertEq(game.totalPendingShortfallWei(), 0);

        uint256 snap = vm.snapshotState();

        // Path A: settle(WinAll) succeeds without underflow and moves shortfall into shortfallOwed.
        CertLib.OutcomeCert memory oc = CertLib.OutcomeCert({
            matchId: id,
            matchLiveDigest: liveDigest,
            outcomeKind: CertLib.HETERO_P1_WINS,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: keccak256("t")
        });
        bytes[3] memory liveSigs =
            [_sign(counterSessionPk, liveDigest), _sign(localSessionPk, liveDigest), _sign(operatorPk, liveDigest)];
        bytes32 ocDigest = CertLib.outcomeDigest(oc);
        bytes[3] memory ocSigs =
            [_sign(counterSessionPk, ocDigest), _sign(localSessionPk, ocDigest), _sign(operatorPk, ocDigest)];
        game.settle(cert, oc, liveSigs, ocSigs);
        assertEq(game.matchShortfallWei(id), 0);
        assertEq(game.totalPendingShortfallWei(), 0);
        assertEq(game.shortfallOwed(player), STAKE);
        assertEq(game.totalShortfallWei(), STAKE);

        // Path B: refundTimeout from Locked also clears slot 18 cleanly without underflow.
        vm.revertToState(snap);
        (,,,,,,,,,,,,,,,, uint64 timeoutOpens) = game.matches(id);
        vm.warp(uint256(timeoutOpens) + 1);
        game.refundTimeout(id);
        assertEq(game.matchShortfallWei(id), 0);
        assertEq(game.totalPendingShortfallWei(), 0);
    }
}
