// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {ShillbotEscrow} from "../src/ShillbotEscrow.sol";
import {VerifyLib} from "../src/VerifyLib.sol";
import {PayoutReference} from "./helpers/PayoutReference.sol";

/// @dev Hostile contract participant that reverts on ETH receive to prove
///      ShillbotEscrow's PullPayment isolation: crediting it never blocks
///      finalization, dispute resolution, or expiry, and only its own
///      `withdraw()` reverts.
contract RevertingEscrowActor {
    ShillbotEscrow public immutable esc;

    constructor(ShillbotEscrow esc_) {
        esc = esc_;
    }

    function createTask(
        bytes32 statementCommitment,
        bytes32 policyId,
        uint8 verificationKind,
        uint64 deadline,
        bool requiresApproval
    ) external payable returns (uint64) {
        return esc.createTask{value: msg.value}(
            statementCommitment, policyId, verificationKind, deadline, requiresApproval
        );
    }

    function cancelTask(uint64 id) external {
        esc.cancelTask(id);
    }

    function claimTask(uint64 id) external {
        esc.claimTask(id);
    }

    function commitWork(uint64 id, bytes32 commitHash) external {
        esc.commitWork(id, commitHash);
    }

    function submitCommittedWork(
        uint64 id,
        bytes32 contentIdHash,
        bytes32 artifactHash,
        bytes32 salt,
        uint64 score,
        bytes calldata sig
    ) external {
        esc.submitCommittedWork(id, contentIdHash, artifactHash, salt, score, sig);
    }

    function submitWork(uint64 id, bytes32 contentIdHash, bytes32 artifactHash) external {
        esc.submitWork(id, contentIdHash, artifactHash);
    }

    function approveTask(uint64 id) external {
        esc.approveTask(id);
    }

    function challengeTask(uint64 id) external payable {
        esc.challengeTask{value: msg.value}(id);
    }

    function tryWithdraw() external returns (bool) {
        try esc.withdraw() {
            return true;
        } catch {
            return false;
        }
    }

    receive() external payable {
        revert("hostile receiver");
    }
}

/// @dev Handler driving randomized task lifecycles (ISA-CHAIN-GAP-3) including:
///      - Split-block `commitWork` and `submitCommittedWork` across competing
///        workers (`worker`, `worker2`, `hostileWorker`), overwrite commits,
///        multi-block rolling, and pause/expire interleavings after commit,
///      - Live `setConfig` rotations (feeBps, treasury, attesterSigner,
///        minEscrowWei, bond params),
///      - `transferOwnership`/`acceptOwnership` governance handoffs,
///      - `withdraw` and permissionless `withdrawFor`,
///      - `pause`/`unpause` interleavings, `expireTask`, `challengeTask`,
///        `resolveChallenge`, `defaultResolve`, and reverting ETH receivers.
contract Handler is Test {
    ShillbotEscrow public esc;

    uint256 public constant ATTESTER_PK_1 = 0xA77E57;
    uint256 public constant ATTESTER_PK_2 = 0xA77E58;
    uint256 public activeAttesterPk = ATTESTER_PK_1;

    address public client = makeAddr("invClient");
    address public worker = makeAddr("invWorker");
    address public worker2 = makeAddr("invWorker2");
    address public challenger = makeAddr("invChallenger");
    address public treasuryA;
    address public treasuryB = makeAddr("invTreasuryB");
    address public owner;
    address public ownerA;
    address public ownerB = makeAddr("invOwnerB");

    RevertingEscrowActor public hostileClient;
    RevertingEscrowActor public hostileWorker;

    struct PendingCommit {
        bool exists;
        bytes32 contentHash;
        bytes32 artifactHash;
        bytes32 salt;
        uint64 commitBlock;
    }

    struct TerminalSnapshot {
        bool recorded;
        ShillbotEscrow.TaskState state;
        address workerAddr;
        bytes32 artifactHash;
        uint128 escrowWei;
        uint128 paymentWei;
        uint128 feeWei;
    }

    uint64 public createdCount;
    mapping(uint64 => uint64) public submitAttempt;
    mapping(uint64 => mapping(address => PendingCommit)) public pendingCommits;
    mapping(uint64 => TerminalSnapshot) public terminalSnapshots;

    constructor(ShillbotEscrow esc_, address owner_, address treasuryA_) {
        esc = esc_;
        owner = owner_;
        ownerA = owner_;
        treasuryA = treasuryA_;
        hostileClient = new RevertingEscrowActor(esc_);
        hostileWorker = new RevertingEscrowActor(esc_);

        vm.deal(client, 1e30);
        vm.deal(worker, 1e30);
        vm.deal(worker2, 1e30);
        vm.deal(challenger, 1e30);
        vm.deal(address(this), 1e30);
    }

    function _sign(bytes32 digest) internal view returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(activeAttesterPk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _pick(uint256 idxSeed) internal view returns (uint64 id, ShillbotEscrow.Task memory t, bool ok) {
        if (createdCount == 0) return (0, t, false);
        id = uint64(bound(idxSeed, 0, createdCount - 1));
        t = esc.getTask(id);
        ok = true;
    }

    function _workerByChoice(uint8 choice) internal view returns (address) {
        uint8 idx = choice % 3;
        if (idx == 0) return worker;
        if (idx == 1) return worker2;
        return address(hostileWorker);
    }

    function _isTerminal(ShillbotEscrow.TaskState s) internal pure returns (bool) {
        return s == ShillbotEscrow.TaskState.Finalized || s == ShillbotEscrow.TaskState.Resolved
            || s == ShillbotEscrow.TaskState.DefaultResolved;
    }

    function _captureTerminalIfNeeded(uint64 id) internal {
        if (terminalSnapshots[id].recorded) return;
        ShillbotEscrow.Task memory t = esc.getTask(id);
        if (_isTerminal(t.state)) {
            terminalSnapshots[id] = TerminalSnapshot({
                recorded: true,
                state: t.state,
                workerAddr: t.worker,
                artifactHash: t.artifactHash,
                escrowWei: t.escrowWei,
                paymentWei: t.paymentWei,
                feeWei: t.feeWei
            });
        }
    }

    function createTask(uint96 escrowSeed, uint8 modeSeed, bool requiresApproval, bool useHostileClient) external {
        if (esc.paused()) return;
        uint256 minEsc = esc.minEscrowWei();
        uint256 maxCap = esc.maxEscrowWei();
        if (maxCap > 2 ether) maxCap = 2 ether;
        if (minEsc > maxCap) minEsc = maxCap;
        uint256 escrow = bound(escrowSeed, minEsc, maxCap);

        // SE-05: mix generic kind-0, generic kind-1, kind-1 OnChainAction, and
        // kind-0 OnChainAction tasks so reopen-on-zero & commit-reveal paths are exercised live.
        uint8 mode = modeSeed % 4;
        uint8 verificationKind = (mode == 1 || mode == 2) ? 1 : 0;
        bytes32 policyId = (mode == 2 || mode == 3) ? VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID : keccak256("inv-policy");

        uint64 deadline = uint64(block.timestamp + 2 days);
        if (useHostileClient) {
            hostileClient.createTask{value: escrow}(
                keccak256("inv-statement"), policyId, verificationKind, deadline, requiresApproval
            );
        } else {
            vm.prank(client);
            esc.createTask{value: escrow}(
                keccak256("inv-statement"), policyId, verificationKind, deadline, requiresApproval
            );
        }
        createdCount++;
    }

    function claim(uint256 idxSeed, uint8 workerChoice) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Open || block.timestamp >= t.deadline) return;
        if (t.verificationKind == VerifyLib.KIND_DETERMINISTIC_ATTESTED && !t.requiresApproval) return;

        address claimant = _workerByChoice(workerChoice);
        if (claimant == t.client || claimant == esc.attesterSigner() || claimant == esc.owner()) return;
        if (esc.workerActiveClaims(claimant) >= esc.maxConcurrentClaims()) return;

        // SE-05: guard/warp past per-worker strike cooldown after an OnChainAction
        // or deterministic score-0 reopen so reopened tasks continue their lifecycle.
        uint64 lastStrike = esc.workerLastStrikeAt(claimant);
        if (lastStrike > 0) {
            uint256 cooldownEnd = uint256(lastStrike) + esc.REOPEN_COOLDOWN_SECS();
            if (block.timestamp < cooldownEnd) {
                if (cooldownEnd >= t.deadline) return;
                vm.warp(cooldownEnd);
            }
        }
        uint64 taskCooldown = esc.reopenCooldownUntil(id, claimant);
        if (taskCooldown > 0 && block.timestamp < taskCooldown) {
            if (taskCooldown >= t.deadline) return;
            vm.warp(taskCooldown);
        }

        if (claimant == address(hostileWorker)) {
            hostileWorker.claimTask(id);
        } else {
            vm.prank(claimant);
            esc.claimTask(id);
        }
    }

    /// @dev Step 1 of split-block commit-reveal (ISA-CHAIN-GAP-3): allows
    ///      interleaved multi-block commits, competing workers committing on
    ///      the same Open task, overwrite commits, and pause/expire after commit.
    function commitWork(uint256 idxSeed, uint8 workerChoice) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Open || block.timestamp >= t.deadline) return;
        if (t.verificationKind != VerifyLib.KIND_DETERMINISTIC_ATTESTED || t.requiresApproval) return;

        address claimant = _workerByChoice(workerChoice);
        if (claimant == t.client || claimant == esc.attesterSigner() || claimant == esc.owner()) return;

        uint64 attempt = ++submitAttempt[id];
        bytes32 contentHash = keccak256(abi.encode("cr-content", id, claimant, attempt));
        bytes32 artifactHash = keccak256(abi.encode("cr-artifact", id, claimant, attempt));
        bytes32 salt = keccak256(abi.encode("cr-salt", id, claimant, attempt));
        bytes32 commitHash =
            keccak256(abi.encode(block.chainid, address(esc), id, claimant, contentHash, artifactHash, salt));

        if (claimant == address(hostileWorker)) {
            hostileWorker.commitWork(id, commitHash);
        } else {
            vm.prank(claimant);
            esc.commitWork(id, commitHash);
        }

        pendingCommits[id][claimant] = PendingCommit({
            exists: true,
            contentHash: contentHash,
            artifactHash: artifactHash,
            salt: salt,
            commitBlock: uint64(vm.getBlockNumber())
        });
    }

    /// @dev Step 2 of split-block commit-reveal (ISA-CHAIN-GAP-3): reveals an
    ///      earlier worker commitment strictly after `commit.blockNumber`.
    function submitCommittedWork(uint256 idxSeed, uint8 workerChoice) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Open || block.timestamp >= t.deadline) return;
        if (t.verificationKind != VerifyLib.KIND_DETERMINISTIC_ATTESTED || t.requiresApproval) return;

        address claimant = _workerByChoice(workerChoice);
        if (claimant == t.client || claimant == esc.attesterSigner() || claimant == esc.owner()) return;

        PendingCommit memory pc = pendingCommits[id][claimant];
        if (!pc.exists) return;
        if (vm.getBlockNumber() <= pc.commitBlock) return;
        if (esc.rejectedArtifacts(id, pc.artifactHash)) return;

        bytes32 digest = VerifyLib.attestationDigest(
            esc.CHAIN_TAG(),
            bytes32(uint256(uint160(address(esc)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, pc.artifactHash),
            VerifyLib.MAX_SCORE
        );
        if (esc.usedAttestations(digest)) return;
        bytes memory sig = _sign(digest);

        if (claimant == address(hostileWorker)) {
            hostileWorker.submitCommittedWork(id, pc.contentHash, pc.artifactHash, pc.salt, VerifyLib.MAX_SCORE, sig);
        } else {
            vm.prank(claimant);
            esc.submitCommittedWork(id, pc.contentHash, pc.artifactHash, pc.salt, VerifyLib.MAX_SCORE, sig);
        }
        delete pendingCommits[id][claimant];
        _captureTerminalIfNeeded(id);
    }

    function rollBlock(uint8 deltaSeed) external {
        vm.roll(vm.getBlockNumber() + bound(deltaSeed, 1, 5));
    }

    function cancel(uint256 idxSeed) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Open) return;
        if (t.verificationKind == VerifyLib.KIND_DETERMINISTIC_ATTESTED && !t.requiresApproval) return;
        if (t.client == address(hostileClient)) {
            hostileClient.cancelTask(id);
        } else {
            vm.prank(t.client);
            esc.cancelTask(id);
        }
        _captureTerminalIfNeeded(id);
    }

    function reclaimExpiredClaim(uint256 idxSeed) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Claimed) return;
        uint64 claimedAt = esc.taskClaimedAt(id);
        if (claimedAt == 0 || block.timestamp <= uint256(claimedAt) + esc.CLAIM_TIMEOUT_SECS()) return;
        if (block.timestamp > t.deadline) return;
        esc.reclaimExpiredClaim(id);
    }

    function submit(uint256 idxSeed) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Claimed || block.timestamp >= t.deadline) return;
        // SE-05: per-task attempt nonce avoids spurious ArtifactAlreadyRejected on reopened tasks.
        uint64 attempt = ++submitAttempt[id];
        bytes32 contentHash = keccak256(abi.encode("content", id, attempt));
        bytes32 artifactHash = keccak256(abi.encode("artifact", id, attempt));
        if (t.worker == address(hostileWorker)) {
            hostileWorker.submitWork(id, contentHash, artifactHash);
        } else {
            vm.prank(t.worker);
            esc.submitWork(id, contentHash, artifactHash);
        }
    }

    function approve(uint256 idxSeed) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Submitted || !t.requiresApproval) return;
        if (block.timestamp > uint256(t.submittedAt) + t.verificationTimeoutSecs) return;
        if (t.client == address(hostileClient)) {
            hostileClient.approveTask(id);
        } else {
            vm.prank(t.client);
            esc.approveTask(id);
        }
    }

    function verify(uint256 idxSeed, uint64 scoreSeed) external {
        if (esc.paused()) return;
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok) return;
        ShillbotEscrow.TaskState required =
            t.requiresApproval ? ShillbotEscrow.TaskState.Approved : ShillbotEscrow.TaskState.Submitted;
        if (t.state != required) return;
        if (block.timestamp > uint256(t.submittedAt) + t.verificationTimeoutSecs) return;
        uint64 score;
        if (
            t.verificationKind == VerifyLib.KIND_DETERMINISTIC_ATTESTED
                || t.policyId == VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID
        ) {
            score = scoreSeed % 2 == 0 ? uint64(VerifyLib.MAX_SCORE) : 0;
        } else {
            score = uint64(bound(scoreSeed, 0, VerifyLib.MAX_SCORE));
        }
        bytes32 digest = VerifyLib.attestationDigest(
            esc.CHAIN_TAG(),
            bytes32(uint256(uint160(address(esc)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, t.artifactHash),
            score
        );
        if (esc.usedAttestations(digest)) return;
        esc.verifyTaskAttested(id, score, _sign(digest));
        _captureTerminalIfNeeded(id);
    }

    /// @dev Deliberately callable even while paused (pause safety policy).
    function challenge(uint256 idxSeed, bool useHostileChallenger) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Verified || block.timestamp >= t.challengeDeadline) return;
        if (t.paymentWei == 0 && t.feeWei == 0) return;
        if (useHostileChallenger && t.worker == address(hostileWorker)) return;
        uint256 bond = uint256(t.escrowWei) * t.challengeBondMultiplier;
        if (bond > type(uint128).max) return;
        if (useHostileChallenger) {
            hostileWorker.challengeTask{value: bond}(id);
        } else {
            vm.prank(challenger);
            esc.challengeTask{value: bond}(id);
        }
    }

    /// @dev Deliberately callable even while paused (MED-05 pause safety policy).
    function finalize(uint256 idxSeed) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Verified || block.timestamp <= t.challengeDeadline) return;
        esc.finalizeTask(id);
        _captureTerminalIfNeeded(id);
    }

    /// @dev Deliberately callable even while paused.
    function resolve(uint256 idxSeed, bool challengerWon) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Disputed || block.timestamp > t.resolutionDeadline) return;
        vm.prank(owner);
        esc.resolveChallenge(id, challengerWon);
        _captureTerminalIfNeeded(id);
    }

    /// @dev Deliberately callable even while paused.
    function defaultResolve(uint256 idxSeed) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok || t.state != ShillbotEscrow.TaskState.Disputed || block.timestamp <= t.resolutionDeadline) return;
        esc.defaultResolve(id);
        _captureTerminalIfNeeded(id);
    }

    /// @dev Deliberately callable even while paused.
    function expire(uint256 idxSeed) external {
        (uint64 id, ShillbotEscrow.Task memory t, bool ok) = _pick(idxSeed);
        if (!ok) return;
        if (t.state == ShillbotEscrow.TaskState.Open || t.state == ShillbotEscrow.TaskState.Claimed) {
            if (block.timestamp <= t.deadline) return;
        } else if (t.state == ShillbotEscrow.TaskState.Submitted || t.state == ShillbotEscrow.TaskState.Approved) {
            if (block.timestamp <= uint256(t.submittedAt) + t.verificationTimeoutSecs) return;
        } else {
            return;
        }
        esc.expireTask(id);
        _captureTerminalIfNeeded(id);
    }

    /// @dev Live config mutation: rotates feeBps, threshold, treasury, attesterSigner,
    ///      minEscrowWei, bond multiplier, slash bps, and timeout windows.
    function updateConfig(
        uint16 feeSeed,
        uint64 thresholdSeed,
        bool useTreasuryB,
        bool useAttester2,
        uint96 minEscrowSeed,
        uint8 bondMultSeed,
        uint16 slashBpsSeed
    ) external {
        uint16 newFeeBps = uint16(bound(feeSeed, 100, 2500));
        uint64 newThreshold = uint64(bound(thresholdSeed, 0, VerifyLib.MAX_SCORE - 1));
        address newTreasury = useTreasuryB ? treasuryB : treasuryA;
        uint256 newPk = useAttester2 ? ATTESTER_PK_2 : ATTESTER_PK_1;
        uint128 newMinEscrow = uint128(bound(minEscrowSeed, 0.001 ether, 0.5 ether));
        uint8 newBondMult = uint8(bound(bondMultSeed, 2, 10));
        uint16 newSlashBps = uint16(bound(slashBpsSeed, 0, 10_000));

        vm.prank(owner);
        esc.setConfig(
            ShillbotEscrow.Config({
                attesterSigner: vm.addr(newPk),
                treasury: newTreasury,
                protocolFeeBps: newFeeBps,
                qualityThreshold: newThreshold,
                challengeWindowSecs: 3600,
                disputeWindowSecs: 1 days,
                verificationTimeoutSecs: 2 days,
                challengeBondMultiplier: newBondMult,
                bondSlashTreasuryBps: newSlashBps,
                minEscrowWei: newMinEscrow,
                maxEscrowWei: 100 ether,
                maxConcurrentClaims: 10
            })
        );
        activeAttesterPk = newPk;
    }

    function rotateOwnership(bool toB) external {
        address nextOwner = toB ? ownerB : ownerA;
        if (nextOwner == owner) return;
        vm.prank(owner);
        esc.transferOwnership(nextOwner);
        vm.prank(nextOwner);
        esc.acceptOwnership();
        owner = nextOwner;
    }

    function togglePause() external {
        bool isPaused = esc.paused();
        vm.prank(owner);
        if (isPaused) {
            esc.unpause();
        } else {
            esc.pause();
        }
    }

    function withdrawOne(uint256 actorSeed) external {
        uint256 idx = bound(actorSeed, 0, 7);
        if (idx == 6) {
            if (esc.withdrawable(address(hostileClient)) == 0) return;
            bool ok = hostileClient.tryWithdraw();
            assertFalse(ok, "reverting client withdraw must fail cleanly in isolation");
            return;
        }
        if (idx == 7) {
            if (esc.withdrawable(address(hostileWorker)) == 0) return;
            bool ok = hostileWorker.tryWithdraw();
            assertFalse(ok, "reverting worker withdraw must fail cleanly in isolation");
            return;
        }
        address[6] memory actors = [client, worker, worker2, challenger, treasuryA, treasuryB];
        address actor = actors[idx];
        if (esc.withdrawable(actor) == 0) return;
        vm.prank(actor);
        esc.withdraw();
    }

    function withdrawForOne(uint256 actorSeed) external {
        address[6] memory actors = [client, worker, worker2, challenger, treasuryA, treasuryB];
        address actor = actors[bound(actorSeed, 0, 5)];
        if (esc.withdrawable(actor) == 0) return;
        esc.withdrawFor(actor);
    }

    function warp(uint256 secsSeed) external {
        vm.warp(block.timestamp + bound(secsSeed, 1, 12 hours));
    }
}

/// @notice Invariant suite for ShillbotEscrow (ISA-CHAIN-GAP-3):
///         1) Exact ETH balance reconciliation across live escrows, bonds, and credits.
///         2) Pinned payment + fee <= escrow.
///         3) Exact task counter and per-worker active claim / taskClaimedAt accounting.
///         4) `state == Open => worker == 0 && submittedAt == 0 && artifactHash == 0`.
///         5) Terminal states (`Finalized`/`Resolved`/`DefaultResolved`) are strictly immutable.
///         6) `withdrawable(address(0)) == 0`.
contract ShillbotEscrowInvariantTest is Test {
    ShillbotEscrow internal esc;
    Handler internal handler;

    address internal owner = makeAddr("invOwner");
    address internal treasury = makeAddr("invTreasury");

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        esc = new ShillbotEscrow(
            keccak256("eip155:84532"),
            owner,
            ShillbotEscrow.Config({
                attesterSigner: vm.addr(0xA77E57),
                treasury: treasury,
                protocolFeeBps: 1000,
                qualityThreshold: 200_000,
                challengeWindowSecs: 3600,
                disputeWindowSecs: 1 days,
                verificationTimeoutSecs: 2 days,
                challengeBondMultiplier: 2,
                bondSlashTreasuryBps: 5000,
                minEscrowWei: 0.001 ether,
                maxEscrowWei: 100 ether,
                maxConcurrentClaims: 10
            })
        );
        handler = new Handler(esc, owner, treasury);
        targetContract(address(handler));
    }

    function _holdsEscrow(ShillbotEscrow.TaskState s) internal pure returns (bool) {
        return s == ShillbotEscrow.TaskState.Open || s == ShillbotEscrow.TaskState.Claimed
            || s == ShillbotEscrow.TaskState.Submitted || s == ShillbotEscrow.TaskState.Approved
            || s == ShillbotEscrow.TaskState.Verified || s == ShillbotEscrow.TaskState.Disputed;
    }

    function invariant_balanceReconciles() public view {
        uint256 liveEscrow;
        uint256 liveBonds;
        uint64 n = handler.createdCount();
        for (uint64 i = 0; i < n; i++) {
            ShillbotEscrow.Task memory t = esc.getTask(i);
            if (_holdsEscrow(t.state)) liveEscrow += t.escrowWei;
            if (t.state == ShillbotEscrow.TaskState.Disputed) liveBonds += t.bondWei;
        }
        uint256 credited = esc.withdrawable(handler.client()) + esc.withdrawable(handler.worker())
            + esc.withdrawable(handler.worker2()) + esc.withdrawable(handler.challenger())
            + esc.withdrawable(handler.treasuryA()) + esc.withdrawable(handler.treasuryB())
            + esc.withdrawable(address(handler.hostileClient())) + esc.withdrawable(address(handler.hostileWorker()));
        assertEq(address(esc).balance, liveEscrow + liveBonds + credited, "balance must reconcile with the accounting");
    }

    function invariant_pinnedPayoutWithinEscrow() public view {
        uint64 n = handler.createdCount();
        for (uint64 i = 0; i < n; i++) {
            ShillbotEscrow.Task memory t = esc.getTask(i);
            assertLe(
                uint256(t.paymentWei) + uint256(t.feeWei), t.escrowWei, "pinned payout + fee must never exceed escrow"
            );
        }
    }

    function invariant_taskCounterMatchesHandler() public view {
        assertEq(esc.nextTaskId(), handler.createdCount(), "every created task is counted exactly once");
    }

    function invariant_activeClaimsAndClaimedAtAccurate() public view {
        uint256 workerClaims;
        uint256 worker2Claims;
        uint256 hostileClaims;
        uint64 n = handler.createdCount();
        for (uint64 i = 0; i < n; i++) {
            ShillbotEscrow.Task memory t = esc.getTask(i);
            if (t.state == ShillbotEscrow.TaskState.Claimed) {
                assertGt(esc.taskClaimedAt(i), 0, "Claimed task must record taskClaimedAt");
                if (t.worker == handler.worker()) workerClaims++;
                if (t.worker == handler.worker2()) worker2Claims++;
                if (t.worker == address(handler.hostileWorker())) hostileClaims++;
            } else {
                assertEq(esc.taskClaimedAt(i), 0, "non-Claimed task must have zero taskClaimedAt");
            }
        }
        assertEq(esc.workerActiveClaims(handler.worker()), workerClaims, "worker active claims exact");
        assertEq(esc.workerActiveClaims(handler.worker2()), worker2Claims, "worker2 active claims exact");
        assertEq(esc.workerActiveClaims(address(handler.hostileWorker())), hostileClaims, "hostile active claims exact");
    }

    function invariant_openTasksHaveZeroSubmissionFields() public view {
        uint64 n = handler.createdCount();
        for (uint64 i = 0; i < n; i++) {
            ShillbotEscrow.Task memory t = esc.getTask(i);
            if (t.state == ShillbotEscrow.TaskState.Open) {
                assertEq(t.worker, address(0), "Open task must have zero worker");
                assertEq(t.submittedAt, 0, "Open task must have zero submittedAt");
                assertEq(t.artifactHash, bytes32(0), "Open task must have zero artifactHash");
                assertEq(t.contentIdHash, bytes32(0), "Open task must have zero contentIdHash");
                assertEq(t.paymentWei, 0, "Open task must have zero paymentWei");
                assertEq(t.feeWei, 0, "Open task must have zero feeWei");
            }
        }
    }

    function invariant_terminalStatesImmutable() public view {
        uint64 n = handler.createdCount();
        for (uint64 i = 0; i < n; i++) {
            (
                bool recorded,
                ShillbotEscrow.TaskState snapState,
                address snapWorker,
                bytes32 snapArtifact,
                uint128 snapEscrow,
                uint128 snapPayment,
                uint128 snapFee
            ) = handler.terminalSnapshots(i);
            if (!recorded) continue;
            ShillbotEscrow.Task memory t = esc.getTask(i);
            assertEq(uint8(t.state), uint8(snapState), "terminal task state must never mutate");
            assertEq(t.worker, snapWorker, "terminal task worker must never mutate");
            assertEq(t.artifactHash, snapArtifact, "terminal task artifactHash must never mutate");
            assertEq(t.escrowWei, snapEscrow, "terminal task escrowWei must never mutate");
            assertEq(t.paymentWei, snapPayment, "terminal task paymentWei must never mutate");
            assertEq(t.feeWei, snapFee, "terminal task feeWei must never mutate");
        }
    }

    function invariant_zeroAddressNeverCredited() public view {
        assertEq(esc.withdrawable(address(0)), 0, "address(0) must never hold withdrawable balance");
    }
}

/// @notice Fuzz: the kind-0 continuum payment must match an independent
///         re-implementation of the Solana `scoring::compute_payment`
///         formula for arbitrary (score, threshold, escrow, feeBps) inside
///         the config bounds — pinning integer-division semantics.
contract ShillbotEscrowPaymentFuzz is Test {
    ShillbotEscrow internal esc;

    uint256 internal constant attesterPk = 0xA77E57;
    address internal owner = makeAddr("fuzzOwner");
    address internal treasury = makeAddr("fuzzTreasury");
    address internal client = makeAddr("fuzzClient");
    address internal worker = makeAddr("fuzzWorker");

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        esc = new ShillbotEscrow(keccak256("eip155:84532"), owner, _cfg(200_000, 1000));
        vm.deal(client, 1000 ether);
    }

    function _cfg(uint64 threshold, uint16 feeBps) internal view returns (ShillbotEscrow.Config memory) {
        return ShillbotEscrow.Config({
            attesterSigner: vm.addr(attesterPk),
            treasury: treasury,
            protocolFeeBps: feeBps,
            qualityThreshold: threshold,
            challengeWindowSecs: 3600,
            disputeWindowSecs: 1 days,
            verificationTimeoutSecs: 2 days,
            challengeBondMultiplier: 2,
            bondSlashTreasuryBps: 5000,
            minEscrowWei: 0.001 ether,
            maxEscrowWei: 100 ether,
            maxConcurrentClaims: 10
        });
    }

    function testFuzz_kind0Payment_matchesReference(uint64 score, uint64 threshold, uint128 escrow, uint16 feeBps)
        public
    {
        score = uint64(bound(score, 0, 1_000_000));
        threshold = uint64(bound(threshold, 0, 999_999));
        escrow = uint128(bound(escrow, 0.001 ether, 100 ether));
        feeBps = uint16(bound(feeBps, 100, 2500));

        vm.prank(owner);
        esc.setConfig(_cfg(threshold, feeBps));

        vm.prank(client);
        uint64 id =
            esc.createTask{value: escrow}(keccak256("s"), keccak256("p"), 0, uint64(block.timestamp + 1 days), false);
        vm.prank(worker);
        esc.claimTask(id);
        vm.prank(worker);
        esc.submitWork(id, keccak256("c"), keccak256("a"));

        ShillbotEscrow.Task memory t = esc.getTask(id);
        bytes32 digest = VerifyLib.attestationDigest(
            esc.CHAIN_TAG(),
            bytes32(uint256(uint160(address(esc)))),
            id,
            VerifyLib.Descriptor(t.verificationKind, t.statementCommitment, t.policyId, t.artifactHash),
            score
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(attesterPk, digest);
        esc.verifyTaskAttested(id, score, abi.encodePacked(r, s, v));

        (uint256 refPayment, uint256 refFee,) = PayoutReference.compute(score, threshold, escrow, feeBps);
        t = esc.getTask(id);
        assertEq(t.paymentWei, refPayment, "payment drift vs reference formula");
        assertEq(t.feeWei, refFee, "fee drift vs reference formula");
        assertLe(uint256(t.paymentWei) + t.feeWei, escrow, "conservation over the escrow");
    }
}
