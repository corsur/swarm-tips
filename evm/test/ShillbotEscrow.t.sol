// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {ShillbotEscrow} from "../src/ShillbotEscrow.sol";
import {VerifyLib} from "../src/VerifyLib.sol";
import {PullPayment} from "../src/base/PullPayment.sol";
import {ChainTagged} from "../src/base/ChainTagged.sol";
import {BoundaryBattery} from "./helpers/BoundaryBattery.sol";

/// @notice Behavioral suite for the Shillbot EVM escrow: full lifecycle per
///         verification kind, every revert path, the attester-signature
///         tamper battery, deadline boundary batteries (via the shared
///         BoundaryBattery helper), pause policy, and Ownable2Step handover.
///         Payment expectations mirror `programs/shillbot/src/scoring.rs`.
contract ShillbotEscrowTest is BoundaryBattery {
    ShillbotEscrow internal esc;

    uint256 internal constant attesterPk = 0xA77E57;
    address internal attester;
    address internal owner = makeAddr("owner");
    address internal treasury = makeAddr("treasury");
    address internal client = makeAddr("client");
    address internal worker = makeAddr("worker");
    address internal challenger = makeAddr("challenger");

    bytes32 internal constant CHAIN_TAG = keccak256("eip155:84532");
    bytes32 internal constant STATEMENT = keccak256("statement");
    bytes32 internal constant POLICY = keccak256("policy");
    bytes32 internal constant CONTENT = keccak256("content");
    bytes32 internal constant ARTIFACT = keccak256("artifact");
    bytes32 internal constant SALT = keccak256("salt");

    uint128 internal constant ESCROW = 1 ether;
    uint16 internal constant FEE_BPS = 1000; // 10%
    uint64 internal constant THRESHOLD = 200_000;
    uint32 internal constant CHALLENGE_WINDOW = 3600;
    uint32 internal constant DISPUTE_WINDOW = 86_400;
    uint32 internal constant VERIFICATION_TIMEOUT = 172_800;
    uint8 internal constant BOND_MULTIPLIER = 2;
    uint16 internal constant BOND_SLASH_BPS = 5000; // 50/50 worker/treasury
    uint256 internal constant BOND = uint256(ESCROW) * BOND_MULTIPLIER;

    /// Task id under test for the BoundaryBattery callbacks (internal
    /// function pointers can't close over locals).
    uint64 internal batteryId;

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        attester = vm.addr(attesterPk);
        esc = new ShillbotEscrow(CHAIN_TAG, owner, _cfg());
        vm.deal(client, 1000 ether);
        vm.deal(worker, 1000 ether);
        vm.deal(challenger, 1000 ether);
    }

    // ----- helpers --------------------------------------------------------

    function _cfg() internal view returns (ShillbotEscrow.Config memory) {
        return ShillbotEscrow.Config({
            attesterSigner: attester,
            treasury: treasury,
            protocolFeeBps: FEE_BPS,
            qualityThreshold: THRESHOLD,
            challengeWindowSecs: CHALLENGE_WINDOW,
            disputeWindowSecs: DISPUTE_WINDOW,
            verificationTimeoutSecs: VERIFICATION_TIMEOUT,
            challengeBondMultiplier: BOND_MULTIPLIER,
            bondSlashTreasuryBps: BOND_SLASH_BPS,
            minEscrowWei: 0.001 ether,
            maxEscrowWei: 100 ether,
            maxConcurrentClaims: 10
        });
    }

    function _create(uint8 kind, bool requiresApproval) internal returns (uint64 id) {
        vm.prank(client);
        id = esc.createTask{value: ESCROW}(STATEMENT, POLICY, kind, uint64(block.timestamp + 1 days), requiresApproval);
    }

    function _claim(uint64 id) internal {
        vm.prank(worker);
        esc.claimTask(id);
    }

    function _submit(uint64 id) internal {
        vm.prank(worker);
        esc.submitWork(id, CONTENT, ARTIFACT);
    }

    /// The canonical attestation digest for a task ON a given escrow, from
    /// its stored descriptor fields — mirrors what the attester service signs.
    function _digestOn(ShillbotEscrow target, uint64 id, uint64 score) internal view returns (bytes32) {
        ShillbotEscrow.Task memory t = target.getTask(id);
        return VerifyLib.attestationDigest(
            target.CHAIN_TAG(),
            bytes32(uint256(uint160(address(target)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, t.artifactHash),
            score
        );
    }

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _verify(uint64 id, uint64 score) internal {
        esc.verifyTaskAttested(id, score, _sign(attesterPk, _digestOn(esc, id, score)));
    }

    /// expectRevert binds to the NEXT external call, so the sig (whose digest
    /// helper calls getTask) must be built before arming the revert.
    function _verifyExpectRevert(uint64 id, uint64 score, bytes4 err) internal {
        bytes memory sig = _sign(attesterPk, _digestOn(esc, id, score));
        vm.expectRevert(err);
        esc.verifyTaskAttested(id, score, sig);
    }

    function _commitHashOn(
        ShillbotEscrow target,
        uint64 id,
        address workerAddr,
        bytes32 contentHash,
        bytes32 artifactHash,
        bytes32 salt
    ) internal view returns (bytes32) {
        return keccak256(abi.encode(block.chainid, address(target), id, workerAddr, contentHash, artifactHash, salt));
    }

    function _digestForArtifactOn(ShillbotEscrow target, uint64 id, bytes32 artifactHash, uint64 score)
        internal
        view
        returns (bytes32)
    {
        ShillbotEscrow.Task memory t = target.getTask(id);
        return VerifyLib.attestationDigest(
            target.CHAIN_TAG(),
            bytes32(uint256(uint160(address(target)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, artifactHash),
            score
        );
    }

    function _commitAndSubmit(uint64 id) internal {
        bytes32 commitHash = _commitHashOn(esc, id, worker, CONTENT, ARTIFACT, SALT);
        vm.prank(worker);
        esc.commitWork(id, commitHash);
        vm.roll(vm.getBlockNumber() + 1);
        bytes memory sig = _sign(attesterPk, _digestForArtifactOn(esc, id, ARTIFACT, VerifyLib.MAX_SCORE));
        vm.prank(worker);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);
    }

    /// Full path to Verified with a kind-1 open-competition passing score via
    /// the frontrun-proof 2-step commit-reveal flow.
    function _toVerified() internal returns (uint64 id) {
        id = _create(1, false);
        _commitAndSubmit(id);
    }

    /// Full path to Disputed.
    function _toDisputed() internal returns (uint64 id) {
        id = _toVerified();
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);
    }

    function _state(uint64 id) internal view returns (ShillbotEscrow.TaskState) {
        return esc.getTask(id).state;
    }

    // ----- constructor + config -------------------------------------------

    function test_chainTag_isKeccakOfCaip2String() public view {
        assertEq(esc.CHAIN_TAG(), keccak256("eip155:84532"), "CHAIN_TAG must be the CAIP-2 hash");
    }

    function test_constructor_storesConfigAndOwner() public view {
        assertEq(esc.owner(), owner);
        assertEq(esc.attesterSigner(), attester);
        assertEq(esc.treasury(), treasury);
        assertEq(esc.protocolFeeBps(), FEE_BPS);
        assertEq(esc.qualityThreshold(), THRESHOLD);
        assertEq(esc.challengeWindowSecs(), CHALLENGE_WINDOW);
        assertEq(esc.disputeWindowSecs(), DISPUTE_WINDOW);
        assertEq(esc.verificationTimeoutSecs(), VERIFICATION_TIMEOUT);
        assertEq(esc.challengeBondMultiplier(), BOND_MULTIPLIER);
        assertEq(esc.bondSlashTreasuryBps(), BOND_SLASH_BPS);
        assertEq(esc.minEscrowWei(), 0.001 ether);
        assertEq(esc.maxEscrowWei(), 100 ether);
        assertEq(esc.nextTaskId(), 0);
    }

    function test_stateEnumValues_matchSolanaWireValues() public pure {
        assertEq(uint8(ShillbotEscrow.TaskState.Open), 0);
        assertEq(uint8(ShillbotEscrow.TaskState.Claimed), 1);
        assertEq(uint8(ShillbotEscrow.TaskState.Submitted), 2);
        assertEq(uint8(ShillbotEscrow.TaskState.Verified), 3);
        assertEq(uint8(ShillbotEscrow.TaskState.Finalized), 4);
        assertEq(uint8(ShillbotEscrow.TaskState.Disputed), 5);
        assertEq(uint8(ShillbotEscrow.TaskState.Resolved), 6);
        assertEq(uint8(ShillbotEscrow.TaskState.Approved), 7);
        assertEq(uint8(ShillbotEscrow.TaskState.DefaultResolved), 8);
    }

    function test_revert_zeroChainTag() public {
        vm.expectRevert(ChainTagged.BadChainTag.selector);
        new ShillbotEscrow(bytes32(0), owner, _cfg());
    }

    function _expectBadConfig(ShillbotEscrow.Config memory cfg) internal {
        vm.expectRevert(ShillbotEscrow.BadConfig.selector);
        new ShillbotEscrow(CHAIN_TAG, owner, cfg);
    }

    function test_revert_configBounds() public {
        ShillbotEscrow.Config memory cfg;

        cfg = _cfg();
        cfg.attesterSigner = address(0);
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.treasury = address(0);
        _expectBadConfig(cfg);
        // Key separation: attester is never the owner or the treasury.
        cfg = _cfg();
        cfg.attesterSigner = owner;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.attesterSigner = treasury;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.protocolFeeBps = 99;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.protocolFeeBps = 2501;
        _expectBadConfig(cfg);
        // Fail loud: threshold == MAX_SCORE silently pays 0.
        cfg = _cfg();
        cfg.qualityThreshold = uint64(VerifyLib.MAX_SCORE);
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.challengeWindowSecs = 59;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.challengeWindowSecs = 30 days + 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.disputeWindowSecs = 1 hours - 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.disputeWindowSecs = 30 days + 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.verificationTimeoutSecs = 1 hours - 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.verificationTimeoutSecs = 90 days + 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.challengeBondMultiplier = 1;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.challengeBondMultiplier = 11;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.bondSlashTreasuryBps = 10_001;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.minEscrowWei = 0;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.minEscrowWei = 9_999;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.maxConcurrentClaims = 0;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.maxConcurrentClaims = 101;
        _expectBadConfig(cfg);
        cfg = _cfg();
        cfg.maxEscrowWei = cfg.minEscrowWei - 1;
        _expectBadConfig(cfg);
    }

    function test_setConfig_ownerOnlyAndApplied() public {
        ShillbotEscrow.Config memory cfg = _cfg();
        cfg.protocolFeeBps = 500;

        vm.prank(client);
        vm.expectRevert(abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, client));
        esc.setConfig(cfg);

        vm.prank(owner);
        esc.setConfig(cfg);
        assertEq(esc.protocolFeeBps(), 500, "setConfig applied");
    }

    // ----- createTask -------------------------------------------------------

    function test_createTask_storesFieldsAndSnapshotsWindows() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, deadline, true);

        assertEq(id, 0);
        assertEq(esc.nextTaskId(), 1, "counter bumped");
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.client, client);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(t.verificationKind, 1);
        assertTrue(t.requiresApproval);
        assertEq(t.escrowWei, ESCROW);
        assertEq(t.statementCommitment, STATEMENT);
        assertEq(t.policyId, POLICY);
        assertEq(t.deadline, deadline);
        assertEq(t.challengeWindowSecs, CHALLENGE_WINDOW, "challenge window snapshotted");
        assertEq(t.disputeWindowSecs, DISPUTE_WINDOW, "dispute window snapshotted");
        assertEq(t.verificationTimeoutSecs, VERIFICATION_TIMEOUT, "verification timeout snapshotted");
        assertEq(address(esc).balance, ESCROW, "escrow held");
    }

    function test_createTask_kind0AllowsZeroCommitments() public {
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(bytes32(0), bytes32(0), 0, uint64(block.timestamp + 1 days), false);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open));
    }

    function test_revert_createTask_bounds() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.startPrank(client);
        // Escrow outside [min, max].
        vm.expectRevert(ShillbotEscrow.BadEscrow.selector);
        esc.createTask{value: 0.001 ether - 1}(STATEMENT, POLICY, 1, deadline, false);
        vm.expectRevert(ShillbotEscrow.BadEscrow.selector);
        esc.createTask{value: 100 ether + 1}(STATEMENT, POLICY, 1, deadline, false);
        // Deadline must be strictly in the future.
        vm.expectRevert(ShillbotEscrow.DeadlinePassed.selector);
        esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, uint64(block.timestamp), false);
        // Unknown verification kind.
        vm.expectRevert(ShillbotEscrow.BadKind.selector);
        esc.createTask{value: ESCROW}(STATEMENT, POLICY, 2, deadline, false);
        // Kind 1 requires the statement + policy commitments.
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.createTask{value: ESCROW}(bytes32(0), POLICY, 1, deadline, false);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.createTask{value: ESCROW}(STATEMENT, bytes32(0), 1, deadline, false);
        vm.stopPrank();
    }

    // ----- claimTask --------------------------------------------------------

    function test_claimTask_setsWorker() public {
        uint64 id = _create(0, false);
        _claim(id);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.worker, worker);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Claimed));
        assertEq(esc.taskClaimedAt(id), uint64(block.timestamp));
    }

    function test_revert_claimTask_rejections() public {
        uint64 id = _create(0, false);
        // Nonexistent id.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.claimTask(id + 1);
        // Deterministic open-competition tasks (kind 1 && !requiresApproval) forbid bare claims (SE-AUD-1/2).
        uint64 detOpen = _create(1, false);
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.claimTask(detOpen);
        // Arms-length for BOTH kinds: the client can't claim its own task.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.claimTask(id);
        // Double claim.
        _claim(id);
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.claimTask(id);
    }

    function _actClaim() internal {
        vm.prank(worker);
        esc.claimTask(batteryId);
    }

    /// Claim closes strictly BEFORE the deadline; the deadline second itself
    /// is dead (expiry opens strictly after — no overlap, no gap ambiguity).
    function test_boundary_claimTask_deadline() public {
        batteryId = _create(0, false);
        assertLiveStrictlyBefore(esc.getTask(batteryId).deadline, ShillbotEscrow.DeadlinePassed.selector, _actClaim);
    }

    // ----- submitWork -------------------------------------------------------

    function test_submitWork_stampsSubmission() public {
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.contentIdHash, CONTENT);
        assertEq(t.artifactHash, ARTIFACT);
        assertEq(t.submittedAt, uint64(block.timestamp));
        assertEq(esc.taskClaimedAt(id), 0, "taskClaimedAt cleared on submit");
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Submitted));
    }

    function test_revert_submitWork_rejections() public {
        uint64 id = _create(0, false);
        // Not yet claimed.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.submitWork(id, CONTENT, ARTIFACT);
        _claim(id);
        // Only the claiming worker may submit.
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.submitWork(id, CONTENT, ARTIFACT);
        // Zero hashes can never verify — rejected at the boundary.
        vm.startPrank(worker);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.submitWork(id, bytes32(0), ARTIFACT);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.submitWork(id, CONTENT, bytes32(0));
        // Past the deadline (dead second at == too, mirroring claim).
        vm.warp(esc.getTask(id).deadline);
        vm.expectRevert(ShillbotEscrow.DeadlinePassed.selector);
        esc.submitWork(id, CONTENT, ARTIFACT);
        vm.stopPrank();
    }

    // ----- approveTask ------------------------------------------------------

    function test_approveTask_gatesVerification() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        // Verification requires Approved for requiresApproval tasks.
        _verifyExpectRevert(id, VerifyLib.MAX_SCORE, ShillbotEscrow.InvalidStatus.selector);

        vm.prank(client);
        esc.approveTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Approved));

        _verify(id, VerifyLib.MAX_SCORE);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Verified));
    }

    function test_revert_approveTask_rejections() public {
        uint64 approvalTask = _create(1, true);
        _claim(approvalTask);
        // Not Submitted yet.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.approveTask(approvalTask);
        _submit(approvalTask);
        // Only the client approves.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.approveTask(approvalTask);
        // Tasks without requiresApproval can't be approved.
        uint64 plain = _create(0, false);
        _claim(plain);
        _submit(plain);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.approveTask(plain);
    }

    // ----- verifyTaskAttested ----------------------------------------------

    function test_verify_kind1Pass_pinsFullEscrowMinusFee() public {
        // Approval-gated kind-1 task uses claim -> submit -> approve -> verifyTaskAttested.
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        uint64 verifyTime = uint64(block.timestamp);
        // Permissionless relay: a random address submits the attester's sig.
        vm.prank(makeAddr("relayer"));
        esc.verifyTaskAttested(id, VerifyLib.MAX_SCORE, _sign(attesterPk, _digestOn(esc, id, VerifyLib.MAX_SCORE)));

        ShillbotEscrow.Task memory t = esc.getTask(id);
        uint256 expectedFee = (uint256(ESCROW) * FEE_BPS) / 10_000;
        assertEq(t.feeWei, expectedFee, "fee = escrow * feeBps");
        assertEq(t.paymentWei, ESCROW - expectedFee, "payment = escrow - fee");
        assertEq(t.verifiedAt, verifyTime);
        assertEq(t.challengeDeadline, verifyTime + CHALLENGE_WINDOW, "challenge window from snapshot");
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Verified));
    }

    function test_verify_kind1Fail_pinsZero() public {
        // With requiresApproval=true, deterministic score-0 does NOT reopen (Solana parity);
        // under SE-AUD-3 it immediately finalizes and refunds full escrow with zero lockup.
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        _verify(id, 0);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.paymentWei, 0, "failing proof pays nothing");
        assertEq(t.feeWei, 0, "no fee on a failing proof");
        assertEq(t.challengeDeadline, 0, "zero challenge-window lockup");
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.withdrawable(client), ESCROW, "full escrow immediately refunded");
    }

    function test_revert_verify_kind1NonBinaryScore() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        _verifyExpectRevert(id, 500_000, ShillbotEscrow.BadScore.selector);
    }

    function test_verify_kind0Midpoint_matchesSolanaFormula() public {
        // Mirrors scoring.rs `payment_midpoint_score`: threshold 200k,
        // score 600k → gross = escrow * 400k/800k, fee 10%.
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        _verify(id, 600_000);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.paymentWei, 0.45 ether, "payment = gross - fee");
        assertEq(t.feeWei, 0.05 ether, "fee = gross * 10%");
    }

    function test_verify_kind0BelowThreshold_pinsZero() public {
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        _verify(id, THRESHOLD - 1);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.paymentWei, 0);
        assertEq(t.feeWei, 0);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Finalized), "SE-AUD-3 immediate finalization");
        assertEq(esc.withdrawable(client), ESCROW, "full escrow immediately refunded");
    }

    function test_revert_verify_kind0ScoreAboveMax() public {
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        _verifyExpectRevert(id, uint64(VerifyLib.MAX_SCORE + 1), ShillbotEscrow.BadScore.selector);
    }

    function test_revert_verify_wrongStateAndDoubleVerify() public {
        uint64 id = _create(0, false);
        _claim(id);
        // Claimed, not Submitted.
        _verifyExpectRevert(id, VerifyLib.MAX_SCORE, ShillbotEscrow.InvalidStatus.selector);
        _submit(id);
        _verify(id, VerifyLib.MAX_SCORE);
        // Already Verified.
        _verifyExpectRevert(id, VerifyLib.MAX_SCORE, ShillbotEscrow.InvalidStatus.selector);
    }

    function test_revert_verify_armsLength_attesterIsWorker() public {
        // Worker claims and submits before attester rotation; rotating
        // attesterSigner to worker still blocks self-attestation at verifyTaskAttested.
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        uint256 workerPk = 0xB0B0;
        address workerKey = vm.addr(workerPk);
        // Create a second task worked by `workerKey`, then rotate attesterSigner to `workerKey`.
        uint64 id2 = _create(0, false);
        vm.prank(workerKey);
        esc.claimTask(id2);
        vm.prank(workerKey);
        esc.submitWork(id2, CONTENT, ARTIFACT);

        ShillbotEscrow.Config memory rotated = _cfg();
        rotated.attesterSigner = workerKey;
        vm.prank(owner);
        esc.setConfig(rotated);

        bytes memory sig = _sign(workerPk, _digestOn(esc, id2, VerifyLib.MAX_SCORE));
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.verifyTaskAttested(id2, VerifyLib.MAX_SCORE, sig);
        // Restore original config so helper invariants stay clean.
        vm.prank(owner);
        esc.setConfig(_cfg());
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Submitted));
    }

    // ----- signature tamper battery ----------------------------------------

    function test_revert_verify_wrongKey() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        bytes memory wrongKeySig = _sign(0xBEEF, _digestOn(esc, id, VerifyLib.MAX_SCORE));
        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.verifyTaskAttested(id, VerifyLib.MAX_SCORE, wrongKeySig);
    }

    function test_revert_verify_tamperedScore() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        // Signed for MAX (pass), relayed with 0 (fail): 0 passes the binary
        // score gate but the digest binds the score → BadSignature.
        bytes memory sigForMax = _sign(attesterPk, _digestOn(esc, id, VerifyLib.MAX_SCORE));
        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.verifyTaskAttested(id, 0, sigForMax);
    }

    function test_revert_verify_replayOntoSecondTask() public {
        // Two byte-identical tasks; the digest binds the task id, so the
        // attestation for one can't pay out the other.
        uint64 a = _create(1, true);
        uint64 b = _create(1, true);
        _claim(a);
        _claim(b);
        _submit(a);
        _submit(b);
        vm.startPrank(client);
        esc.approveTask(a);
        esc.approveTask(b);
        vm.stopPrank();
        bytes memory sigForA = _sign(attesterPk, _digestOn(esc, a, VerifyLib.MAX_SCORE));
        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.verifyTaskAttested(b, VerifyLib.MAX_SCORE, sigForA);
        // The bound task still verifies.
        esc.verifyTaskAttested(a, VerifyLib.MAX_SCORE, sigForA);
    }

    function test_revert_verify_tamperedArtifactHash() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        // Attester signed a digest over a DIFFERENT artifact than the one
        // submitted on-chain.
        ShillbotEscrow.Task memory t = esc.getTask(id);
        bytes32 digest = VerifyLib.attestationDigest(
            CHAIN_TAG,
            bytes32(uint256(uint160(address(esc)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, keccak256("other-artifact")),
            VerifyLib.MAX_SCORE
        );
        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.verifyTaskAttested(id, VerifyLib.MAX_SCORE, _sign(attesterPk, digest));
    }

    function test_revert_verify_chainTagAndContractBinding() public {
        // Same lifecycle on two more escrows: one on another chain tag, one
        // on the same tag (different address). An attestation authored for
        // THIS escrow must verify on neither.
        vm.chainId(1);
        ShillbotEscrow otherChain = new ShillbotEscrow(keccak256("eip155:1"), owner, _cfg());
        vm.chainId(84532);
        ShillbotEscrow sameChain = new ShillbotEscrow(CHAIN_TAG, owner, _cfg());

        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        for (uint256 i = 0; i < 2; i++) {
            ShillbotEscrow target = i == 0 ? otherChain : sameChain;
            vm.prank(client);
            uint64 tid = target.createTask{value: ESCROW}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), true);
            vm.prank(worker);
            target.claimTask(tid);
            vm.prank(worker);
            target.submitWork(tid, CONTENT, ARTIFACT);
            vm.prank(client);
            target.approveTask(tid);
            // Signature over the ORIGINAL escrow's digest (its chain tag +
            // contract id) — must not execute on the other deployment.
            bytes memory foreignSig = _sign(attesterPk, _digestOn(esc, id, VerifyLib.MAX_SCORE));
            vm.expectRevert(ShillbotEscrow.BadSignature.selector);
            target.verifyTaskAttested(tid, VerifyLib.MAX_SCORE, foreignSig);
        }
    }

    // ----- challengeTask ----------------------------------------------------

    function test_challengeTask_armsResolutionDeadline() public {
        uint64 id = _toVerified();
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Disputed));
        assertEq(t.challenger, challenger);
        assertEq(t.bondWei, BOND);
        assertEq(t.resolutionDeadline, uint64(block.timestamp) + DISPUTE_WINDOW, "resolution deadline ALWAYS armed");
        assertEq(address(esc).balance, ESCROW + BOND, "escrow + bond held");
    }

    function test_revert_challengeTask_bondMustBeExact() public {
        uint64 id = _toVerified();
        vm.startPrank(challenger);
        vm.expectRevert(ShillbotEscrow.BadBond.selector);
        esc.challengeTask{value: BOND - 1}(id);
        vm.expectRevert(ShillbotEscrow.BadBond.selector);
        esc.challengeTask{value: BOND + 1}(id);
        vm.stopPrank();
    }

    function test_revert_challengeTask_wrongState() public {
        uint64 id = _create(1, false);
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.challengeTask{value: BOND}(id);
    }

    function _actChallenge() internal {
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(batteryId);
    }

    function _actFinalize() internal {
        esc.finalizeTask(batteryId);
    }

    /// challengeDeadline battery: challenge is `t <` (dead second at ==),
    /// finalize is `t >` — together the boundary second belongs to NEITHER,
    /// so a challenge and a finalize can never both be valid in one block.
    function test_boundary_challengeDeadline() public {
        batteryId = _toVerified();
        uint256 deadline = esc.getTask(batteryId).challengeDeadline;
        assertLiveStrictlyBefore(deadline, ShillbotEscrow.DeadlinePassed.selector, _actChallenge);
        assertLiveStrictlyAfter(deadline, ShillbotEscrow.DeadlineNotReached.selector, _actFinalize);
    }

    // ----- finalizeTask -----------------------------------------------------

    function test_finalizeTask_paysPinnedAmounts() public {
        // kind-0 midpoint so the remainder leg is nonzero.
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);
        _verify(id, 600_000);
        vm.warp(esc.getTask(id).challengeDeadline + 1);
        esc.finalizeTask(id);

        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.withdrawable(worker), 0.45 ether, "worker credited pinned payment");
        assertEq(esc.withdrawable(treasury), 0.05 ether, "treasury credited pinned fee");
        assertEq(esc.withdrawable(client), 0.5 ether, "client credited the remainder");

        uint256 before = worker.balance;
        vm.prank(worker);
        esc.withdraw();
        assertEq(worker.balance, before + 0.45 ether, "withdraw realizes the credit");
        assertEq(esc.withdrawable(worker), 0);
        vm.prank(worker);
        vm.expectRevert(PullPayment.NothingToWithdraw.selector);
        esc.withdraw();
    }

    function test_finalizeTask_failingProofRefundsClient() public {
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        // Under SE-AUD-3, a zero-payout verification immediately finalizes and
        // refunds the client without locking funds for `challengeWindowSecs`.
        _verify(id, 0);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.withdrawable(worker), 0, "failing proof pays nothing");
        assertEq(esc.withdrawable(client), ESCROW, "full escrow immediately home to the client");
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(id);
    }

    function test_revert_finalizeTask_wrongState() public {
        uint64 id = _toDisputed();
        vm.warp(block.timestamp + 30 days);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(id);
    }

    // ----- resolveChallenge -------------------------------------------------

    function test_resolveChallenge_challengerWon() public {
        uint64 id = _toDisputed();
        vm.prank(owner);
        esc.resolveChallenge(id, true);

        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW, "escrow home to the client");
        assertEq(esc.withdrawable(challenger), BOND, "bond back to the challenger");
        assertEq(esc.withdrawable(worker), 0, "worker gets nothing");
        assertEq(esc.withdrawable(treasury), 0, "no fee on a rejected task");
    }

    function test_resolveChallenge_workerWon_slashesBond() public {
        uint64 id = _toDisputed();
        ShillbotEscrow.Task memory t = esc.getTask(id);
        vm.prank(owner);
        esc.resolveChallenge(id, false);

        uint256 bondHalf = BOND / 2; // bondSlashTreasuryBps = 5000
        assertEq(esc.withdrawable(worker), uint256(t.paymentWei) + (BOND - bondHalf), "payment + bond share");
        assertEq(esc.withdrawable(treasury), uint256(t.feeWei) + bondHalf, "fee + bond share");
        assertEq(esc.withdrawable(client), ESCROW - t.paymentWei - t.feeWei, "remainder");
        assertEq(esc.withdrawable(challenger), 0, "challenger loses the bond");
        // Conservation: everything credited, nothing stranded.
        uint256 credited = esc.withdrawable(worker) + esc.withdrawable(treasury) + esc.withdrawable(client);
        assertEq(credited, ESCROW + BOND, "escrow + bond fully routed");
    }

    function test_revert_resolveChallenge_notOwner() public {
        uint64 id = _toDisputed();
        vm.prank(challenger);
        vm.expectRevert(abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, challenger));
        esc.resolveChallenge(id, true);
    }

    function _actResolveChallenge() internal {
        vm.prank(owner);
        esc.resolveChallenge(batteryId, false);
    }

    function _actDefaultResolve() internal {
        esc.defaultResolve(batteryId);
    }

    /// resolutionDeadline battery: owner adjudication runs THROUGH the
    /// deadline second (`<=`), the permissionless default strictly after
    /// (`>`) — a clean handoff with no overlap and no dead second.
    function test_boundary_resolutionDeadline() public {
        batteryId = _toDisputed();
        uint256 deadline = esc.getTask(batteryId).resolutionDeadline;
        assertLiveThrough(deadline, ShillbotEscrow.DeadlinePassed.selector, _actResolveChallenge);
        assertLiveStrictlyAfter(deadline, ShillbotEscrow.DeadlineNotReached.selector, _actDefaultResolve);
    }

    // ----- defaultResolve ---------------------------------------------------

    function test_defaultResolve_paysPinnedAndReturnsBondUnslashed() public {
        uint64 id = _toDisputed();
        ShillbotEscrow.Task memory t = esc.getTask(id);
        vm.warp(uint256(t.resolutionDeadline) + 1);
        // Permissionless liveness crank.
        vm.prank(makeAddr("crank"));
        esc.defaultResolve(id);

        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.DefaultResolved));
        assertEq(esc.withdrawable(worker), t.paymentWei, "pinned payment executes");
        assertEq(esc.withdrawable(treasury), t.feeWei, "pinned fee executes");
        assertEq(esc.withdrawable(client), ESCROW - t.paymentWei - t.feeWei, "remainder");
        assertEq(esc.withdrawable(challenger), BOND, "bond back UN-SLASHED");
    }

    function test_defaultResolve_worksWhilePaused() public {
        uint64 id = _toDisputed();
        vm.warp(uint256(esc.getTask(id).resolutionDeadline) + 1);
        vm.prank(owner);
        esc.pause();
        esc.defaultResolve(id); // liveness path must survive a pause
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.DefaultResolved));
    }

    // ----- expireTask -------------------------------------------------------

    function test_expireTask_openAndClaimed() public {
        uint64 openTask = _create(1, false);
        uint64 claimedTask = _create(0, false);
        _claim(claimedTask);
        vm.warp(uint256(esc.getTask(openTask).deadline) + 1);

        esc.expireTask(openTask);
        esc.expireTask(claimedTask);
        assertEq(uint8(_state(openTask)), uint8(ShillbotEscrow.TaskState.Resolved), "EVM expiry maps to Resolved");
        assertEq(uint8(_state(claimedTask)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.taskClaimedAt(claimedTask), 0, "taskClaimedAt cleared on Claimed expiry");
        assertEq(esc.withdrawable(client), 2 * uint256(ESCROW), "both escrows home");
    }

    function _actExpire() internal {
        esc.expireTask(batteryId);
    }

    /// Verification-timeout battery: Submitted tasks expire strictly after
    /// submittedAt + the SNAPSHOTTED timeout.
    function test_boundary_expireTask_verificationTimeout() public {
        batteryId = _create(0, false);
        _claim(batteryId);
        _submit(batteryId);
        ShillbotEscrow.Task memory t = esc.getTask(batteryId);
        assertLiveStrictlyAfter(
            uint256(t.submittedAt) + t.verificationTimeoutSecs, ShillbotEscrow.DeadlineNotReached.selector, _actExpire
        );
    }

    function test_expireTask_approvedUsesSubmittedAtAnchor() public {
        // Approval does NOT reset the verification-timeout clock.
        uint64 id = _create(1, true);
        _claim(id);
        _submit(id);
        uint64 submittedAt = esc.getTask(id).submittedAt;
        vm.warp(block.timestamp + 1000);
        vm.prank(client);
        esc.approveTask(id);
        vm.warp(uint256(submittedAt) + VERIFICATION_TIMEOUT + 1);
        esc.expireTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW);
    }

    function test_revert_expireTask_wrongState() public {
        uint64 id = _toVerified();
        vm.warp(block.timestamp + 365 days);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.expireTask(id);
    }

    function test_expireTask_worksWhilePaused() public {
        uint64 id = _create(1, false);
        vm.warp(uint256(esc.getTask(id).deadline) + 1);
        vm.prank(owner);
        esc.pause();
        esc.expireTask(id); // liveness path must survive a pause
        assertEq(esc.withdrawable(client), ESCROW);
    }

    // ----- pause policy -----------------------------------------------------

    function test_pause_blocksStateChangingEntryPoints() public {
        uint64 verifiedForFinalize = _toVerified();
        uint64 verifiedForChallenge = _toVerified();
        uint64 disputed = _toDisputed();
        uint64 claimed = _create(0, false);
        _claim(claimed);
        uint64 open = _create(0, false);
        uint64 detOpen = _create(1, false);
        vm.prank(worker);
        esc.commitWork(detOpen, _commitHashOn(esc, detOpen, worker, CONTENT, ARTIFACT, SALT));
        vm.roll(vm.getBlockNumber() + 1);

        vm.prank(owner);
        esc.pause();

        vm.prank(client);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), false);
        vm.prank(worker);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.claimTask(open);
        vm.prank(worker);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.commitWork(detOpen, _commitHashOn(esc, detOpen, worker, CONTENT, ARTIFACT, SALT));
        bytes memory detSig = _sign(attesterPk, _digestForArtifactOn(esc, detOpen, ARTIFACT, VerifyLib.MAX_SCORE));
        vm.prank(worker);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.submitCommittedWork(detOpen, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, detSig);
        vm.prank(worker);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.submitWork(claimed, CONTENT, ARTIFACT);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.verifyTaskAttested(claimed, 0, "");
        vm.prank(client);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        esc.approveTask(claimed);

        // SE-AUD-1: cancelTask and reclaimExpiredClaim remain available while paused
        // for non-open-competition tasks; open-competition deterministic tasks still
        // reject cancelTask (GHSA-jhx9-j2m3-757w).
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(detOpen);
        vm.prank(client);
        esc.cancelTask(open);
        assertEq(uint8(_state(open)), uint8(ShillbotEscrow.TaskState.Resolved));

        // HIGH-18: challengeTask and resolveChallenge MUST succeed while paused
        // so an emergency pause cannot run out challengeDeadline unchallenged.
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(verifiedForChallenge);
        assertEq(uint8(_state(verifiedForChallenge)), uint8(ShillbotEscrow.TaskState.Disputed));

        vm.prank(owner);
        esc.resolveChallenge(disputed, true);
        assertEq(uint8(_state(disputed)), uint8(ShillbotEscrow.TaskState.Resolved));

        // MED-05: finalizeTask is exempt from pause so unchallenged Verified escrows
        // can never be frozen indefinitely by a pause, while challenged tasks still
        // revert InvalidStatus.
        vm.warp(uint256(esc.getTask(verifiedForFinalize).challengeDeadline) + 1);
        esc.finalizeTask(verifiedForFinalize);
        assertEq(uint8(_state(verifiedForFinalize)), uint8(ShillbotEscrow.TaskState.Finalized));
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(verifiedForChallenge);

        vm.prank(owner);
        esc.unpause();
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(verifiedForChallenge);
    }

    function test_pause_exemptsChallengeAndResolve_preventsForcedAutoFinalize() public {
        uint64 id = _toVerified();
        uint64 challengeDl = esc.getTask(id).challengeDeadline;

        // Emergency pause immediately after verification.
        vm.prank(owner);
        esc.pause();

        // Challenger disputes WHILE PAUSED before challengeDeadline expires.
        vm.warp(challengeDl - 1);
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Disputed));

        // Even past challengeDeadline, finalizeTask reverts InvalidStatus because
        // the challenge landed (state is Disputed, not Verified).
        vm.warp(uint256(challengeDl) + 10);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(id);

        // Owner resolves in challenger's favor WHILE PAUSED, and both parties withdraw.
        vm.prank(owner);
        esc.resolveChallenge(id, true);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW, "client refunded while paused");
        assertEq(esc.withdrawable(challenger), BOND, "challenger bond returned while paused");

        vm.prank(client);
        esc.withdraw();
        vm.prank(challenger);
        esc.withdraw();
    }

    // ----- CRIT-04: OnChainAction (11) VOW v1 policy & score-0 reopen -------

    function test_onChainAction_scoreZeroBeforeDeadline_reopensTaskForNewWorker() public {
        uint64 deadline = uint64(block.timestamp + 2 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, VerifyLib.KIND_DETERMINISTIC_ATTESTED, deadline, true
        );

        // Worker 1 claims, submits, and client approves an action receipt that fails RPC-quorum verification (score = 0).
        _claim(id);
        _submit(id);
        vm.prank(client);
        esc.approveTask(id);
        bytes32 failDigest = _digestOn(esc, id, 0);
        bytes memory failSig = _sign(attesterPk, failDigest);

        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.TaskReopened(id, worker, failDigest);
        esc.verifyTaskAttested(id, 0, failSig);

        // Task reopened in-place: Open, unclaimed, submission fields zeroed, escrow intact.
        ShillbotEscrow.Task memory reopened = esc.getTask(id);
        assertEq(uint8(reopened.state), uint8(ShillbotEscrow.TaskState.Open), "reopened to Open");
        assertEq(reopened.worker, address(0), "worker cleared");
        assertEq(reopened.contentIdHash, bytes32(0), "contentIdHash cleared");
        assertEq(reopened.artifactHash, bytes32(0), "artifactHash cleared");
        assertEq(reopened.submittedAt, 0, "submittedAt cleared");
        assertEq(reopened.verifiedAt, 0, "verifiedAt cleared");
        assertEq(reopened.challengeDeadline, 0, "challengeDeadline cleared");
        assertEq(reopened.paymentWei, 0, "paymentWei cleared");
        assertEq(reopened.feeWei, 0, "feeWei cleared");
        assertEq(reopened.escrowWei, ESCROW, "escrow preserved");
        assertEq(address(esc).balance, ESCROW, "contract balance intact");

        // Second worker claims, submits valid proof, client approves, verifies MAX_SCORE, and finalizes.
        address worker2 = makeAddr("worker2");
        bytes32 content2 = keccak256("tx-hash-2");
        bytes32 artifact2 = keccak256("receipt-2");
        vm.prank(worker2);
        esc.claimTask(id);
        vm.prank(worker2);
        esc.submitWork(id, content2, artifact2);
        vm.prank(client);
        esc.approveTask(id);

        bytes32 passDigest = _digestOn(esc, id, VerifyLib.MAX_SCORE);
        esc.verifyTaskAttested(id, VerifyLib.MAX_SCORE, _sign(attesterPk, passDigest));
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Verified));

        vm.warp(uint256(esc.getTask(id).challengeDeadline) + 1);
        esc.finalizeTask(id);

        uint256 expectedFee = (uint256(ESCROW) * FEE_BPS) / 10_000;
        assertEq(esc.withdrawable(worker2), ESCROW - expectedFee, "worker2 paid");
        assertEq(esc.withdrawable(worker), 0, "failed worker1 paid nothing");
        assertEq(esc.withdrawable(treasury), expectedFee, "treasury fee credited");
        assertEq(
            address(esc).balance,
            esc.withdrawable(worker2) + esc.withdrawable(treasury) + esc.withdrawable(client),
            "exact wei conservation across reopen + finalize"
        );
    }

    function test_onChainAction_scoreZeroAtOrAfterDeadline_doesNotReopenRefundsClient() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, VerifyLib.KIND_ORACLE_METRICS, deadline, false
        );

        _claim(id);
        _submit(id);

        // Verification lands AT the deadline (not strictly before) -> must NOT reopen into a dead window;
        // under SE-AUD-3 it immediately finalizes and refunds full escrow with zero lockup.
        vm.warp(deadline);
        esc.verifyTaskAttested(id, 0, _sign(attesterPk, _digestOn(esc, id, 0)));

        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Finalized), "SE-AUD-3 immediate finalization");
        assertEq(t.paymentWei, 0);
        assertEq(t.feeWei, 0);
        assertEq(esc.withdrawable(client), ESCROW, "client immediately recovers full escrow");
    }

    function test_onChainAction_enforcesBinaryScoreEvenOnKind0() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, VerifyLib.KIND_ORACLE_METRICS, deadline, false
        );
        _claim(id);
        _submit(id);

        _verifyExpectRevert(id, 500_000, ShillbotEscrow.BadScore.selector);
    }

    // ----- ownership --------------------------------------------------------

    function test_ownable2Step_handover() public {
        address newOwner = makeAddr("newOwner");
        vm.prank(owner);
        esc.transferOwnership(newOwner);
        // Two-step: nothing changes until acceptance.
        assertEq(esc.owner(), owner);
        vm.prank(newOwner);
        esc.acceptOwnership();
        assertEq(esc.owner(), newOwner);

        // Old owner has lost its powers; the new owner has them.
        vm.prank(owner);
        vm.expectRevert(abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, owner));
        esc.pause();
        vm.prank(newOwner);
        esc.pause();
        assertTrue(esc.paused());
    }

    // ----- snapshot immunity + conservation ---------------------------------

    /// A setConfig AFTER task creation must not move the task's windows: the
    /// schedule was snapshotted at create.
    function test_setConfig_cannotMoveLiveTaskWindows() public {
        uint64 id = _create(1, false);
        ShillbotEscrow.Config memory cfg = _cfg();
        cfg.challengeWindowSecs = 60;
        cfg.disputeWindowSecs = 1 hours;
        vm.prank(owner);
        esc.setConfig(cfg);

        _commitAndSubmit(id);
        assertEq(
            esc.getTask(id).challengeDeadline,
            uint64(block.timestamp) + CHALLENGE_WINDOW,
            "challenge window is the snapshot, not the live config"
        );
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);
        assertEq(
            esc.getTask(id).resolutionDeadline,
            uint64(block.timestamp) + DISPUTE_WINDOW,
            "dispute window is the snapshot, not the live config"
        );
    }

    /// After a full mixed run the contract holds exactly the sum of
    /// withdrawable credits; draining them leaves zero — no stranded wei.
    function test_conservation_noStrandedWei() public {
        // Finalized happy path.
        uint64 a = _create(0, false);
        _claim(a);
        _submit(a);
        _verify(a, 600_000);
        // Disputed → default-resolved path.
        uint64 b = _toDisputed();
        // Expired path.
        uint64 c = _create(1, false);

        vm.warp(uint256(esc.getTask(b).resolutionDeadline) + 1);
        esc.finalizeTask(a);
        esc.defaultResolve(b);
        esc.expireTask(c);

        uint256 credited = esc.withdrawable(client) + esc.withdrawable(worker) + esc.withdrawable(treasury)
            + esc.withdrawable(challenger);
        assertEq(address(esc).balance, credited, "balance == sum of credits");

        vm.prank(client);
        esc.withdraw();
        vm.prank(worker);
        esc.withdraw();
        vm.prank(treasury);
        esc.withdraw();
        vm.prank(challenger);
        esc.withdraw();
        assertEq(address(esc).balance, 0, "fully drained, no stranded wei");
    }

    function test_P2_06_verifyTaskAttested_rejectsReplayAndDuplicateRejectedArtifact() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, VerifyLib.KIND_ORACLE_METRICS, deadline, false
        );

        _claim(id);
        _submit(id);
        bytes32 failDigest = _digestOn(esc, id, 0);
        bytes memory failSig = _sign(attesterPk, failDigest);
        esc.verifyTaskAttested(id, 0, failSig);
        assertTrue(esc.usedAttestations(failDigest), "consumed attestation digest recorded");
        assertTrue(esc.rejectedArtifacts(id, ARTIFACT), "rejected artifact recorded on reopen");

        // Re-claim and attempt to resubmit the exact same failed artifact:
        // MUST revert ArtifactAlreadyRejected at submitWork so nobody can
        // trap client escrow behind AttestationUsed until verificationTimeout.
        address worker2 = makeAddr("replayWorker");
        vm.prank(worker2);
        esc.claimTask(id);
        vm.prank(worker2);
        vm.expectRevert(ShillbotEscrow.ArtifactAlreadyRejected.selector);
        esc.submitWork(id, CONTENT, ARTIFACT);

        // Submitting a fresh artifact after reopen still succeeds and resolves
        // cleanly (cannot replay old failSig, and fresh score-0 post-deadline refunds immediately under SE-AUD-3).
        bytes32 freshArtifact = keccak256("fresh-attempt-2");
        vm.prank(worker2);
        esc.submitWork(id, CONTENT, freshArtifact);

        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.verifyTaskAttested(id, 0, failSig);

        vm.warp(deadline + 1);
        bytes32 freshFailDigest = _digestOn(esc, id, 0);
        bytes memory freshFailSig = _sign(attesterPk, freshFailDigest);
        esc.verifyTaskAttested(id, 0, freshFailSig);
        assertEq(uint8(esc.getTask(id).state), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.getTask(id).paymentWei, 0, "post-deadline score-0 resolves cleanly to client refund");
        assertEq(esc.withdrawable(client), ESCROW, "client immediately refunded");
    }

    function test_P2_09_setConfig_cannotRepriceOrChangeSlashBpsOfLiveTasks() public {
        // Create a kind-0 task under original FEE_BPS (1000), THRESHOLD (200_000), BOND_SLASH_BPS (5000).
        uint64 id = _create(0, false);

        // Owner changes ALL THREE parameters after task creation.
        ShillbotEscrow.Config memory cfg = _cfg();
        cfg.qualityThreshold = 800_000;
        cfg.protocolFeeBps = 2500;
        cfg.bondSlashTreasuryBps = 10_000;
        vm.prank(owner);
        esc.setConfig(cfg);

        _claim(id);
        _submit(id);
        // Score 600_000 < new threshold (800_000), but > snapshotted threshold (200_000):
        // gross = 1 ETH * (600k - 200k) / 800k = 0.5 ETH; fee = 10% = 0.05 ETH; payment = 0.45 ETH.
        _verify(id, 600_000);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(t.paymentWei, 0.45 ether, "priced with snapshotted qualityThreshold & protocolFeeBps");
        assertEq(t.feeWei, 0.05 ether, "fee computed with snapshotted protocolFeeBps");

        // Challenge and resolve for worker: bond slash uses snapshotted 5000 bps, NOT live 10_000 bps.
        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);
        vm.prank(owner);
        esc.resolveChallenge(id, false);

        assertEq(esc.withdrawable(worker), 0.45 ether + BOND / 2, "worker gets 50% of slashed bond from snapshot");
        assertEq(esc.withdrawable(treasury), 0.05 ether + BOND / 2, "treasury gets 50% of slashed bond from snapshot");
    }

    function test_EVM10_acceptOwnership_rejectsAttesterSigner() public {
        vm.prank(owner);
        esc.transferOwnership(attester);
        vm.prank(attester);
        vm.expectRevert(ShillbotEscrow.BadConfig.selector);
        esc.acceptOwnership();
        assertEq(esc.owner(), owner, "attester cannot assume ownership");
    }

    // ----- MED-05: renounceOwnership, paused finalizeTask, verification timeout, strike cooldown

    function test_MED05_renounceOwnershipReverts() public {
        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.BadConfig.selector);
        esc.renounceOwnership();
        assertEq(esc.owner(), owner, "owner preserved");
    }

    function test_MED05_approveAndVerifyRevertPastVerificationTimeout() public {
        // 1) approveTask reverts strictly after submittedAt + verificationTimeoutSecs.
        uint64 idApprove = _create(1, true);
        _claim(idApprove);
        _submit(idApprove);
        uint64 submittedAtA = esc.getTask(idApprove).submittedAt;

        vm.warp(uint256(submittedAtA) + VERIFICATION_TIMEOUT + 1);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.DeadlinePassed.selector);
        esc.approveTask(idApprove);
        // Clean handoff: expireTask succeeds at the exact same timestamp.
        esc.expireTask(idApprove);
        assertEq(uint8(_state(idApprove)), uint8(ShillbotEscrow.TaskState.Resolved));

        // 2) verifyTaskAttested succeeds AT submittedAt + verificationTimeoutSecs and reverts at +1.
        uint64 idVerify = _create(0, false);
        _claim(idVerify);
        _submit(idVerify);
        uint64 submittedAtV = esc.getTask(idVerify).submittedAt;

        vm.warp(uint256(submittedAtV) + VERIFICATION_TIMEOUT + 1);
        _verifyExpectRevert(idVerify, VerifyLib.MAX_SCORE, ShillbotEscrow.DeadlinePassed.selector);

        // At exact boundary (`<=`), verification still succeeds.
        uint64 idExact = _create(0, false);
        _claim(idExact);
        _submit(idExact);
        uint64 submittedAtE = esc.getTask(idExact).submittedAt;
        vm.warp(uint256(submittedAtE) + VERIFICATION_TIMEOUT);
        _verify(idExact, VerifyLib.MAX_SCORE);
        assertEq(uint8(_state(idExact)), uint8(ShillbotEscrow.TaskState.Verified));
    }

    function test_MED05_onChainActionReopenEnforcesPerWorkerStrikeCooldown() public {
        uint64 deadline = uint64(block.timestamp + 1 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, VerifyLib.KIND_ORACLE_METRICS, deadline, false
        );

        _claim(id);
        _submit(id);
        uint64 strikeTs = uint64(block.timestamp);
        _verify(id, 0); // score 0 before deadline -> reopens + strikes `worker`
        assertEq(esc.workerLastStrikeAt(worker), strikeTs, "strike timestamp recorded");

        // Failing worker CANNOT immediately re-claim during the 60s cooldown.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.StrikeCooldownActive.selector);
        esc.claimTask(id);

        vm.warp(uint256(strikeTs) + esc.REOPEN_COOLDOWN_SECS() - 1);
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.StrikeCooldownActive.selector);
        esc.claimTask(id);

        // Another unaffected worker CAN claim immediately without cooldown!
        uint256 snap = vm.snapshotState();
        address otherWorker = makeAddr("otherWorker");
        vm.prank(otherWorker);
        esc.claimTask(id);
        assertEq(esc.getTask(id).worker, otherWorker, "different worker unaffected by strike");
        vm.revertToState(snap);

        // Once cooldown elapses (`>= lastStrike + 60`), original worker can claim again.
        vm.warp(uint256(strikeTs) + esc.REOPEN_COOLDOWN_SECS());
        vm.prank(worker);
        esc.claimTask(id);
        assertEq(esc.getTask(id).worker, worker, "worker allowed after cooldown elapses");
    }

    /// F3-4 + SE-AUD-1/2: deterministic open-competition tasks (`kind == 1 &&
    /// !requiresApproval`) cannot be squatted with bare `claimTask` or blocked
    /// by a score-0 submission — failed attempts revert without locking the task,
    /// leaving it `Open` for any honest prover to commit + reveal a valid proof.
    function test_F3_4_deterministicLeanProof_openCompetitionStaysOpenUntilValidCommitReveal() public {
        uint64 id = _create(VerifyLib.KIND_DETERMINISTIC_ATTESTED, false);

        // Bare claimTask is rejected on deterministic open-competition tasks.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.claimTask(id);

        // A worker attempting to reveal a score-0 proof is rejected without locking escrow.
        bytes32 badCommit = _commitHashOn(esc, id, worker, CONTENT, ARTIFACT, SALT);
        vm.prank(worker);
        esc.commitWork(id, badCommit);
        vm.roll(vm.getBlockNumber() + 1);
        bytes memory zeroSig = _sign(attesterPk, _digestForArtifactOn(esc, id, ARTIFACT, 0));
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.BadScore.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, 0, zeroSig);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open), "task remains Open");

        // Second honest prover commits + reveals a valid MAX_SCORE proof and gets paid!
        address prover2 = makeAddr("prover2");
        bytes32 c2 = keccak256("valid-proof-content");
        bytes32 a2 = keccak256("valid-proof-artifact");
        bytes32 s2 = keccak256("valid-proof-salt");
        vm.prank(prover2);
        esc.commitWork(id, _commitHashOn(esc, id, prover2, c2, a2, s2));
        vm.roll(vm.getBlockNumber() + 1);
        bytes memory passSig = _sign(attesterPk, _digestForArtifactOn(esc, id, a2, VerifyLib.MAX_SCORE));
        vm.prank(prover2);
        esc.submitCommittedWork(id, c2, a2, s2, VerifyLib.MAX_SCORE, passSig);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Verified));

        vm.warp(esc.getTask(id).challengeDeadline + 1);
        esc.finalizeTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.withdrawable(prover2) + esc.withdrawable(treasury), ESCROW, "exact wei conservation");
    }

    // ----- SE-01 / SE-02 / SE-03 pre-bounty audit hardening -----------------

    function test_SE01_maxEscrowWeiOverflowCap() public {
        uint128 maxAllowed = type(uint128).max / 10;

        ShillbotEscrow.Config memory tooHigh = _cfg();
        tooHigh.maxEscrowWei = maxAllowed + 1;
        _expectBadConfig(tooHigh);

        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.BadConfig.selector);
        esc.setConfig(tooHigh);

        ShillbotEscrow.Config memory exactCap = _cfg();
        exactCap.maxEscrowWei = maxAllowed;
        vm.prank(owner);
        esc.setConfig(exactCap);
        assertEq(esc.maxEscrowWei(), maxAllowed, "exact uint128.max / MAX_BOND_MULTIPLIER admitted");
    }

    function test_SE02_attesterRejectedEarlyInCreateAndClaim() public {
        vm.deal(attester, 10 ether);

        vm.prank(attester);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), false);

        uint64 id = _create(0, false);
        vm.prank(attester);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.claimTask(id);

        uint64 detId = _create(1, false);
        vm.prank(attester);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.commitWork(detId, _commitHashOn(esc, detId, attester, CONTENT, ARTIFACT, SALT));
    }

    function test_SE02_challengeBondMultiplierSnapshottedAtCreate() public {
        uint64 id = _toVerified();
        assertEq(esc.getTask(id).challengeBondMultiplier, BOND_MULTIPLIER, "bond multiplier snapshotted");

        // Owner increases live challengeBondMultiplier from 2x to 10x after task creation.
        ShillbotEscrow.Config memory updated = _cfg();
        updated.challengeBondMultiplier = 10;
        vm.prank(owner);
        esc.setConfig(updated);

        // Live 10x bond is rejected; snapshotted 2x bond succeeds.
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.BadBond.selector);
        esc.challengeTask{value: uint256(ESCROW) * 10}(id);

        vm.prank(challenger);
        esc.challengeTask{value: BOND}(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Disputed));
        assertEq(esc.getTask(id).bondWei, BOND, "bond pinned from task snapshot");
    }

    function test_SE02_challengeTask_rejectsZeroPayoutAndWorkerSelfChallenge() public {
        // 1) Verified zero-payout task (kind-0 below threshold) cannot be challenged.
        uint64 zeroId = _create(0, false);
        _claim(zeroId);
        _submit(zeroId);
        _verify(zeroId, THRESHOLD - 1);
        assertEq(esc.getTask(zeroId).paymentWei, 0);
        assertEq(esc.getTask(zeroId).feeWei, 0);

        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.challengeTask{value: BOND}(zeroId);

        // 2) Worker cannot self-challenge their own verified task.
        uint64 paidId = _toVerified();
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.challengeTask{value: BOND}(paidId);
    }

    function test_SE03_revert_mismatchedChainTagForBlockChainId() public {
        // block.chainid is 84532 in setUp; passing eip155:1 or eip155:31337 must revert.
        vm.expectRevert(ChainTagged.BadChainTag.selector);
        new ShillbotEscrow(keccak256("eip155:1"), owner, _cfg());

        vm.expectRevert(ChainTagged.BadChainTag.selector);
        new ShillbotEscrow(keccak256("eip155:31337"), owner, _cfg());
    }

    function test_P1_06_minEscrowFloor10000AndMaxConcurrentClaimsEnforced() public {
        // 1) minEscrowWei == 10_000 accepted and produces non-zero fee at 1% (100 bps).
        ShillbotEscrow.Config memory cfg = _cfg();
        cfg.minEscrowWei = 10_000;
        cfg.maxConcurrentClaims = 2;
        vm.prank(owner);
        esc.setConfig(cfg);
        assertEq(esc.minEscrowWei(), 10_000);
        assertEq(esc.maxConcurrentClaims(), 2);

        // 2) Worker can hold at most maxConcurrentClaims (2) Claimed tasks simultaneously.
        uint64 id0 = _create(0, false);
        uint64 id1 = _create(0, false);
        uint64 id2 = _create(0, false);

        _claim(id0);
        _claim(id1);
        assertEq(esc.workerActiveClaims(worker), 2);

        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.MaxConcurrentClaimsExceeded.selector);
        esc.claimTask(id2);

        // Submitting id0 frees a claim slot so id2 can be claimed.
        _submit(id0);
        assertEq(esc.workerActiveClaims(worker), 1);
        _claim(id2);
        assertEq(esc.workerActiveClaims(worker), 2);

        // Expiring Claimed id1 frees a claim slot; expiring Submitted id0 does NOT double-decrement.
        vm.warp(block.timestamp + 3 days + 1);
        esc.expireTask(id1);
        assertEq(esc.workerActiveClaims(worker), 1, "Claimed expiry decrements active claims");
        esc.expireTask(id0);
        assertEq(esc.workerActiveClaims(worker), 1, "Submitted expiry does not double-decrement");
        esc.expireTask(id2);
        assertEq(esc.workerActiveClaims(worker), 0, "all claims cleanly released");
    }

    // ----- Blind Audit #4 hardening: SE-AUD-1 .. SE-AUD-4 -------------------

    function test_SE_AUD_1_maxTaskDeadlineHorizonEnforced() public {
        uint64 exactMax = uint64(block.timestamp + esc.MAX_TASK_DEADLINE_SECS());
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, exactMax, false);
        assertEq(esc.getTask(id).deadline, exactMax, "exact 365-day horizon admitted");

        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.BadConfig.selector);
        esc.createTask{value: ESCROW}(STATEMENT, POLICY, 1, exactMax + 1, false);
    }

    function test_SE_AUD_1_cancelTask_refundsClientAndEnforcesGuards() public {
        uint64 id = _create(0, false);

        // Non-client cannot cancel.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.cancelTask(id);
        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.cancelTask(id);

        // Nonexistent task reverts InvalidStatus.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(id + 99);

        // Client cancels Open kind-0 task -> full escrow credited immediately, terminal Resolved.
        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.TaskCancelled(id, client, ESCROW);
        vm.prank(client);
        esc.cancelTask(id);

        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW);
        uint256 balBefore = client.balance;
        vm.prank(client);
        esc.withdraw();
        assertEq(client.balance, balBefore + ESCROW);
        assertEq(address(esc).balance, 0);

        // Double cancel and post-cancel claim revert InvalidStatus.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(id);
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.claimTask(id);

        // Approval-gated deterministic task (kind=1, requiresApproval=true) CAN be cancelled while Open.
        uint64 approvalDet = _create(VerifyLib.KIND_DETERMINISTIC_ATTESTED, true);
        vm.prank(client);
        esc.cancelTask(approvalDet);
        assertEq(uint8(_state(approvalDet)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW);

        // Open-competition deterministic task (kind=1, requiresApproval=false) CANNOT be cancelled (GHSA-jhx9-j2m3-757w).
        uint64 openCompDet = _create(VerifyLib.KIND_DETERMINISTIC_ATTESTED, false);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(openCompDet);
        assertEq(uint8(_state(openCompDet)), uint8(ShillbotEscrow.TaskState.Open));

        // Cannot cancel a Claimed or Submitted task.
        uint64 claimed = _create(0, false);
        _claim(claimed);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(claimed);

        _submit(claimed);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(claimed);
    }

    // GHSA-jhx9-j2m3-757w regression test (reported by Drax3041-tech):
    // On open-competition deterministic tasks (`kind == 1 && !requiresApproval`),
    // a malicious client cannot call `cancelTask` before `commitWork`, after
    // observing `WorkCommitted` in block B, or by front-running `submitCommittedWork`
    // in block B + 1; the honest worker's valid reveal succeeds and pays out cleanly,
    // while unfulfilled open-competition tasks remain reclaimable via `expireTask`
    // strictly after `deadline`.
    function test_GHSA_jhx9_cancelTask_revertsOnOpenCompetitionDeterministicTask() public {
        uint64 id = _create(VerifyLib.KIND_DETERMINISTIC_ATTESTED, false);

        // 1) Before commitWork: client cannot cancel open-competition deterministic task.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(esc.withdrawable(client), 0);
        assertEq(address(esc).balance, ESCROW);

        // 2) Block B: honest worker submits commitWork.
        uint64 commitBlock = uint64(block.number);
        bytes32 commitHash = _commitHashOn(esc, id, worker, CONTENT, ARTIFACT, SALT);
        vm.prank(worker);
        esc.commitWork(id, commitHash);

        // Client monitors WorkCommitted in block B and attempts rug-pull cancelTask -> reverts.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(esc.withdrawable(client), 0);

        // 3) Block B + 1: client attempts to front-run submitCommittedWork with cancelTask -> reverts.
        vm.roll(commitBlock + 1);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(esc.withdrawable(client), 0);

        // 4) Honest worker's submitCommittedWork succeeds cleanly in block B + 1 and pays out.
        bytes32 digest = _digestForArtifactOn(esc, id, ARTIFACT, VerifyLib.MAX_SCORE);
        bytes memory sig = _sign(attesterPk, digest);
        vm.prank(worker);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        uint256 expectedFee = (uint256(ESCROW) * FEE_BPS) / 10_000;
        uint128 expectedPay = uint128(ESCROW - expectedFee);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Verified));
        assertEq(t.worker, worker);
        assertEq(t.paymentWei, expectedPay);
        assertEq(t.feeWei, expectedFee);

        vm.warp(uint256(t.challengeDeadline) + 1);
        esc.finalizeTask(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(esc.withdrawable(worker), expectedPay, "honest worker paid");
        assertEq(esc.withdrawable(treasury), expectedFee, "treasury fee credited");
        assertEq(esc.withdrawable(client), 0, "malicious client recovers nothing");

        uint256 workerBalBefore = worker.balance;
        vm.prank(worker);
        esc.withdraw();
        assertEq(worker.balance, workerBalBefore + expectedPay);
        vm.prank(treasury);
        esc.withdraw();
        assertEq(address(esc).balance, 0, "exact wei conservation");

        // 5) Liveness: an unfulfilled open-competition task is still reclaimable via expireTask after deadline.
        uint64 unfulfilled = _create(VerifyLib.KIND_DETERMINISTIC_ATTESTED, false);
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.cancelTask(unfulfilled);
        vm.warp(uint256(esc.getTask(unfulfilled).deadline) + 1);
        esc.expireTask(unfulfilled);
        assertEq(uint8(_state(unfulfilled)), uint8(ShillbotEscrow.TaskState.Resolved));
        assertEq(esc.withdrawable(client), ESCROW, "unfulfilled escrow recovered via expireTask");
    }

    function test_SE_AUD_1_reclaimExpiredClaim_evictsSquatterAndImposesCooldown() public {
        uint64 deadline = uint64(block.timestamp + 3 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(bytes32(0), bytes32(0), 0, deadline, false);

        // Cannot reclaim while Open.
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.reclaimExpiredClaim(id);

        uint64 claimedAt = uint64(block.timestamp);
        _claim(id);
        assertEq(esc.taskClaimedAt(id), claimedAt);
        assertEq(esc.workerActiveClaims(worker), 1);

        // At exact boundary (`claimedAt + CLAIM_TIMEOUT_SECS`), reclaim reverts DeadlineNotReached.
        vm.warp(uint256(claimedAt) + esc.CLAIM_TIMEOUT_SECS());
        vm.expectRevert(ShillbotEscrow.DeadlineNotReached.selector);
        esc.reclaimExpiredClaim(id);

        // Strictly after CLAIM_TIMEOUT_SECS (and <= deadline), anyone can reclaim.
        uint64 reclaimTs = uint64(uint256(claimedAt) + esc.CLAIM_TIMEOUT_SECS() + 1);
        vm.warp(reclaimTs);
        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.TaskReopened(id, worker, bytes32(0));
        vm.prank(makeAddr("keeper"));
        esc.reclaimExpiredClaim(id);

        ShillbotEscrow.Task memory reopened = esc.getTask(id);
        assertEq(uint8(reopened.state), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(reopened.worker, address(0));
        assertEq(esc.taskClaimedAt(id), 0);
        assertEq(esc.workerActiveClaims(worker), 0);
        assertEq(esc.reopenCooldownUntil(id, worker), reclaimTs + esc.REOPEN_COOLDOWN_SECS());

        // Evicted squatter CANNOT immediately re-claim during REOPEN_COOLDOWN_SECS.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.StrikeCooldownActive.selector);
        esc.claimTask(id);

        // Honest worker2 CAN claim immediately, and client CAN cancel immediately!
        uint256 snap = vm.snapshotState();
        address worker2 = makeAddr("honestWorker2");
        vm.prank(worker2);
        esc.claimTask(id);
        assertEq(esc.getTask(id).worker, worker2);
        vm.revertToState(snap);

        uint256 snap2 = vm.snapshotState();
        vm.prank(client);
        esc.cancelTask(id);
        assertEq(esc.withdrawable(client), ESCROW);
        vm.revertToState(snap2);

        // After REOPEN_COOLDOWN_SECS elapses, original worker can claim again.
        vm.warp(uint256(reclaimTs) + esc.REOPEN_COOLDOWN_SECS());
        _claim(id);
        assertEq(esc.workerActiveClaims(worker), 1);

        // Strictly past task deadline, reclaimExpiredClaim reverts DeadlinePassed (handoff to expireTask).
        vm.warp(uint256(deadline) + 1);
        vm.expectRevert(ShillbotEscrow.DeadlinePassed.selector);
        esc.reclaimExpiredClaim(id);
        esc.expireTask(id);
        assertEq(esc.workerActiveClaims(worker), 0);
        assertEq(esc.withdrawable(client), ESCROW);
    }

    function test_SE_AUD_1_reclaimExpiredClaim_worksWhilePaused() public {
        uint64 deadline = uint64(block.timestamp + 3 days);
        vm.prank(client);
        uint64 id = esc.createTask{value: ESCROW}(bytes32(0), bytes32(0), 0, deadline, false);
        uint64 claimedAt = uint64(block.timestamp);
        _claim(id);

        vm.prank(owner);
        esc.pause();
        vm.warp(uint256(claimedAt) + esc.CLAIM_TIMEOUT_SECS() + 1);
        esc.reclaimExpiredClaim(id);
        assertEq(uint8(_state(id)), uint8(ShillbotEscrow.TaskState.Open));
        assertEq(esc.workerActiveClaims(worker), 0);

        // Client can immediately cancel and withdraw while still paused.
        vm.prank(client);
        esc.cancelTask(id);
        vm.prank(client);
        esc.withdraw();
        assertEq(address(esc).balance, 0);
    }

    function test_SE_AUD_1_and_2_commitReveal_happyPathAndFrontrunRejection() public {
        uint64 id = _create(1, false);
        uint64 kind0Id = _create(0, false);
        uint64 approvalId = _create(1, true);

        // commitWork rejected on non-(kind 1 && !requiresApproval) tasks and zero hash.
        vm.startPrank(worker);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.commitWork(kind0Id, keccak256("x"));
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.commitWork(approvalId, keccak256("x"));
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.commitWork(id, bytes32(0));
        vm.stopPrank();

        // Client cannot commit on own task.
        vm.prank(client);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.commitWork(id, _commitHashOn(esc, id, client, CONTENT, ARTIFACT, SALT));

        // Step 1: Honest worker commits in block B.
        uint64 commitBlock = uint64(block.number);
        bytes32 commitHash = _commitHashOn(esc, id, worker, CONTENT, ARTIFACT, SALT);
        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.WorkCommitted(id, worker, commitHash, commitBlock);
        vm.prank(worker);
        esc.commitWork(id, commitHash);

        (bytes32 storedHash, uint64 storedBlock) = esc.workCommits(id, worker);
        assertEq(storedHash, commitHash);
        assertEq(storedBlock, commitBlock);

        bytes32 digest = _digestForArtifactOn(esc, id, ARTIFACT, VerifyLib.MAX_SCORE);
        bytes memory sig = _sign(attesterPk, digest);

        // Same-block reveal MUST revert CommitmentNotMature.
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.CommitmentNotMature.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);

        // Advance to block B + 1.
        vm.roll(commitBlock + 1);

        // Frontrunner 1 (no prior commit) copying victim's mempool reveal MUST revert BadCommitment.
        address frontrunner = makeAddr("mevSearcher");
        vm.prank(frontrunner);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);

        // Frontrunner 2 bundling commitWork + submitCommittedWork in block B + 1 MUST revert CommitmentNotMature.
        bytes32 attackerCommit = _commitHashOn(esc, id, frontrunner, CONTENT, ARTIFACT, SALT);
        vm.startPrank(frontrunner);
        esc.commitWork(id, attackerCommit);
        vm.expectRevert(ShillbotEscrow.CommitmentNotMature.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);
        vm.stopPrank();

        // Wrong salt / wrong artifact / wrong score / wrong sig all revert.
        vm.startPrank(worker);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, keccak256("wrong-salt"), VerifyLib.MAX_SCORE, sig);
        vm.expectRevert(ShillbotEscrow.BadScore.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, 500_000, sig);
        vm.expectRevert(ShillbotEscrow.BadSignature.selector);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, _sign(0xBEEF, digest));
        vm.stopPrank();

        // Cross-task commit replay: worker committed on `id`, cannot reveal on `id2`.
        uint64 id2 = _create(1, false);
        vm.prank(worker);
        vm.expectRevert(ShillbotEscrow.BadCommitment.selector);
        esc.submitCommittedWork(id2, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);

        // Step 2: Honest worker reveals in block B + 1 -> atomic Open -> Verified!
        uint256 expectedFee = (uint256(ESCROW) * FEE_BPS) / 10_000;
        uint128 expectedPay = uint128(ESCROW - expectedFee);
        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.TaskClaimed(id, worker);
        vm.expectEmit(true, false, false, true, address(esc));
        emit ShillbotEscrow.WorkSubmitted(id, CONTENT, ARTIFACT);
        vm.expectEmit(true, false, false, true, address(esc));
        emit ShillbotEscrow.TaskVerified(id, VerifyLib.MAX_SCORE, expectedPay, uint128(expectedFee), digest);
        vm.prank(worker);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, sig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Verified));
        assertEq(t.worker, worker);
        assertEq(t.contentIdHash, CONTENT);
        assertEq(t.artifactHash, ARTIFACT);
        assertEq(t.paymentWei, expectedPay);
        assertEq(t.feeWei, expectedFee);
        assertEq(esc.workerActiveClaims(worker), 0, "atomic reveal holds no Claimed slot");
        assertTrue(esc.usedAttestations(digest));

        // Commit cleared after reveal.
        (storedHash, storedBlock) = esc.workCommits(id, worker);
        assertEq(storedHash, bytes32(0));
        assertEq(storedBlock, 0);

        // Finalize after challenge window -> exact ETH conservation.
        vm.warp(uint256(t.challengeDeadline) + 1);
        esc.finalizeTask(id);
        assertEq(esc.withdrawable(worker), expectedPay);
        assertEq(esc.withdrawable(treasury), expectedFee);
        assertEq(esc.withdrawable(client), 0);
    }

    function test_SE_AUD_3_zeroPayoutImmediatelyFinalizesWithZeroLockup() public {
        uint64 id = _create(0, false);
        _claim(id);
        _submit(id);

        bytes32 digest = _digestOn(esc, id, THRESHOLD - 1);
        bytes memory sig = _sign(attesterPk, digest);

        vm.expectEmit(true, false, false, true, address(esc));
        emit ShillbotEscrow.TaskVerified(id, THRESHOLD - 1, 0, 0, digest);
        vm.expectEmit(true, true, false, true, address(esc));
        emit ShillbotEscrow.TaskFinalized(id, worker, 0, 0);
        esc.verifyTaskAttested(id, THRESHOLD - 1, sig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        assertEq(uint8(t.state), uint8(ShillbotEscrow.TaskState.Finalized));
        assertEq(t.challengeDeadline, 0, "no challenge window lockup");
        assertEq(esc.withdrawable(client), ESCROW, "full escrow immediately credited to client");
        assertEq(esc.withdrawable(worker), 0);
        assertEq(esc.withdrawable(treasury), 0);

        // Client withdraws in the SAME block with zero delay.
        uint256 before = client.balance;
        vm.prank(client);
        esc.withdraw();
        assertEq(client.balance, before + ESCROW);
        assertEq(address(esc).balance, 0);

        // Neither challengeTask nor finalizeTask can touch the immediately finalized task.
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.challengeTask{value: BOND}(id);
        vm.expectRevert(ShillbotEscrow.InvalidStatus.selector);
        esc.finalizeTask(id);
    }

    function test_SE_AUD_4_ownerArmsLengthExcludedAcrossAllEntryPoints() public {
        vm.deal(owner, 100 ether);
        vm.deal(attester, 100 ether);

        // 1) owner cannot claimTask.
        uint64 kind0 = _create(0, false);
        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.claimTask(kind0);

        // 2) owner cannot commitWork or submitCommittedWork.
        uint64 det = _create(1, false);
        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.commitWork(det, _commitHashOn(esc, det, owner, CONTENT, ARTIFACT, SALT));

        // Even if a worker committed BEFORE becoming owner via 2-step handover,
        // submitCommittedWork rejects them once they are owner().
        address futureOwner = makeAddr("futureOwner");
        vm.prank(futureOwner);
        esc.commitWork(det, _commitHashOn(esc, det, futureOwner, CONTENT, ARTIFACT, SALT));
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(owner);
        esc.transferOwnership(futureOwner);
        vm.prank(futureOwner);
        esc.acceptOwnership();

        bytes memory detSig = _sign(attesterPk, _digestForArtifactOn(esc, det, ARTIFACT, VerifyLib.MAX_SCORE));
        vm.prank(futureOwner);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.submitCommittedWork(det, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, detSig);

        // Transfer ownership back to `owner`.
        vm.prank(futureOwner);
        esc.transferOwnership(owner);
        vm.prank(owner);
        esc.acceptOwnership();

        // 3) owner (and attester) cannot challengeTask.
        uint64 verifiedId = _toVerified();
        vm.prank(owner);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.challengeTask{value: BOND}(verifiedId);
        vm.prank(attester);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.challengeTask{value: BOND}(verifiedId);

        // 4) Post-claim ownership handover to `t.worker` is rejected at verifyTaskAttested.
        _claim(kind0);
        _submit(kind0);
        vm.prank(owner);
        esc.transferOwnership(worker);
        vm.prank(worker);
        esc.acceptOwnership();
        _verifyExpectRevert(kind0, 600_000, ShillbotEscrow.NotParticipant.selector);

        // 5) Post-challenge ownership handover to `t.challenger` blocks self-adjudication
        //    in resolveChallenge while defaultResolve preserves liveness.
        vm.prank(worker);
        esc.transferOwnership(owner);
        vm.prank(owner);
        esc.acceptOwnership();
        uint64 disputedId = _toDisputed();
        vm.prank(owner);
        esc.transferOwnership(challenger);
        vm.prank(challenger);
        esc.acceptOwnership();
        vm.prank(challenger);
        vm.expectRevert(ShillbotEscrow.NotParticipant.selector);
        esc.resolveChallenge(disputedId, true);
        vm.warp(uint256(esc.getTask(disputedId).resolutionDeadline) + 1);
        esc.defaultResolve(disputedId);
        assertEq(uint8(_state(disputedId)), uint8(ShillbotEscrow.TaskState.DefaultResolved));
    }
}
