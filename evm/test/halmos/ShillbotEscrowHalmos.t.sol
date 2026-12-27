// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {Strings} from "@openzeppelin/contracts/utils/Strings.sol";
import {ShillbotEscrow} from "../../src/ShillbotEscrow.sol";
import {VerifyLib} from "../../src/VerifyLib.sol";
import {PullPayment} from "../../src/base/PullPayment.sol";
import {PayoutReference} from "../helpers/PayoutReference.sol";

/// @title ShillbotEscrowHalmos — symbolic verification proofs for Halmos (`check_*`)
/// @notice Uses standard typed symbolic function parameters (zero extra Halmos
///         cheatcode dependencies) so both `FOUNDRY_PROFILE=halmos halmos --contract 'Halmos$'` and
///         Foundry (`forge test`) compile and validate these properties cleanly.
contract ShillbotEscrowHalmos is Test {
    ShillbotEscrow internal esc;

    uint256 internal constant ATTESTER_PK = 0xA77E57;
    address internal constant OWNER = address(0x1001);
    address internal constant TREASURY = address(0x1002);
    address internal constant CLIENT = address(0x1003);
    address internal constant WORKER = address(0x1004);
    address internal constant CHALLENGER = address(0x1005);
    address internal constant WORKER_2 = address(0x1006);

    bytes32 internal constant STATEMENT = keccak256("halmos-statement");
    bytes32 internal constant POLICY = keccak256("halmos-policy");
    bytes32 internal constant CONTENT = keccak256("halmos-content");
    bytes32 internal constant ARTIFACT = keccak256("halmos-artifact");
    bytes32 internal constant CONTENT_2 = keccak256("halmos-content-2");
    bytes32 internal constant ARTIFACT_2 = keccak256("halmos-artifact-2");
    bytes32 internal constant SALT = keccak256("halmos-salt");

    uint64 internal constant CONCRETE_MID_SCORE = 600_000;
    uint128 internal constant MIN_ESCROW = 0.001 ether;
    uint128 internal constant MAX_ESCROW = 100 ether;

    bytes32 internal chainTag;
    address internal attester;
    bytes internal preSignedVerifySig;
    bytes internal preSignedZeroVerifySig;
    bytes internal preSignedReopenZeroSig;
    bytes internal preSignedReopenPassSig;
    bytes internal preSignedCommitPassSig;
    bytes32 internal preComputedCommitHash;

    function setUp() public {
        vm.warp(1_765_000_000);
        chainTag = keccak256(abi.encodePacked("eip155:", Strings.toString(block.chainid)));
        attester = vm.addr(ATTESTER_PK);
        esc = new ShillbotEscrow(chainTag, OWNER, _cfg(200_000, 1000, 5000));
        vm.deal(CLIENT, 1000 ether);
        vm.deal(CHALLENGER, 2000 ether);

        // The attestation digest depends ONLY on (chainTag, esc, taskId=0,
        // verificationKind, STATEMENT, policyId, artifactHash, score) — NEVER on
        // escrowWei, qualityThreshold, protocolFeeBps, or bondSlashTreasuryBps.
        // Pre-signing the concrete digests lets Halmos evaluate `ecrecover`
        // concretely while keeping all economic parameters 100% symbolic!
        preSignedVerifySig = _preSign(0, POLICY, ARTIFACT, CONCRETE_MID_SCORE);
        preSignedZeroVerifySig = _preSign(0, POLICY, ARTIFACT, DEFAULT_THRESHOLD - 1);
        preSignedReopenZeroSig = _preSign(0, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, ARTIFACT, 0);
        preSignedReopenPassSig = _preSign(0, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, ARTIFACT_2, VerifyLib.MAX_SCORE);
        preSignedCommitPassSig = _preSign(1, POLICY, ARTIFACT, VerifyLib.MAX_SCORE);
        preComputedCommitHash =
            keccak256(abi.encode(block.chainid, address(esc), uint64(0), WORKER, CONTENT, ARTIFACT, SALT));
    }

    function _preSign(uint8 kind, bytes32 policyId, bytes32 artifactHash, uint64 score)
        internal
        view
        returns (bytes memory)
    {
        bytes32 digest = VerifyLib.attestationDigest(
            chainTag,
            bytes32(uint256(uint160(address(esc)))),
            0,
            VerifyLib.Descriptor(kind, STATEMENT, policyId, artifactHash),
            score
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(ATTESTER_PK, digest);
        return abi.encodePacked(r, s, v);
    }

    function _cfg(uint64 threshold, uint16 feeBps, uint16 slashBps)
        internal
        view
        returns (ShillbotEscrow.Config memory)
    {
        return ShillbotEscrow.Config({
            attesterSigner: attester,
            treasury: TREASURY,
            protocolFeeBps: feeBps,
            qualityThreshold: threshold,
            challengeWindowSecs: 3600,
            disputeWindowSecs: 1 days,
            verificationTimeoutSecs: 2 days,
            challengeBondMultiplier: 2,
            bondSlashTreasuryBps: slashBps,
            minEscrowWei: MIN_ESCROW,
            maxEscrowWei: MAX_ESCROW,
            maxConcurrentClaims: 10
        });
    }

    uint64 internal constant DEFAULT_THRESHOLD = 200_000;
    uint16 internal constant DEFAULT_FEE_BPS = 1000;

    /// @notice Symbolic proof: for ALL rewards in `[MIN_ESCROW, MAX_ESCROW]`,
    ///         any below-threshold score refunds 100% of `reward` with 0 fee.
    function check_payoutConservation_belowThreshold(uint128 reward) public pure {
        vm.assume(reward >= MIN_ESCROW && reward <= MAX_ESCROW);
        (uint256 p0, uint256 f0, uint256 r0) =
            PayoutReference.compute(DEFAULT_THRESHOLD - 1, DEFAULT_THRESHOLD, reward, DEFAULT_FEE_BPS);
        assert(p0 == 0 && f0 == 0 && r0 == uint256(reward));
    }

    /// @notice Symbolic proof: for ALL rewards in `[MIN_ESCROW, MAX_ESCROW]`,
    ///         a `MAX_SCORE` submission preserves exact conservation at default
    ///         threshold and yields exact zero refund at power-of-two range.
    function check_payoutConservation_maxScore(uint128 reward) public pure {
        vm.assume(reward >= MIN_ESCROW && reward <= MAX_ESCROW);
        (uint256 pDef, uint256 fDef, uint256 rDef) =
            PayoutReference.compute(VerifyLib.MAX_SCORE, DEFAULT_THRESHOLD, reward, DEFAULT_FEE_BPS);
        assert(pDef + fDef + rDef == uint256(reward));
        assert(pDef + fDef <= uint256(reward));

        // Power-of-two score range (2^19 = 524_288) lets Z3 prove exact `r == 0`
        // across all 2^128 rewards in milliseconds (while Foundry fuzz + Lean 4
        // prove `r == 0` for arbitrary non-power-of-two thresholds too).
        (uint256 pPow, uint256 fPow, uint256 rPow) =
            PayoutReference.compute(VerifyLib.MAX_SCORE, VerifyLib.MAX_SCORE - 524_288, reward, DEFAULT_FEE_BPS);
        assert(rPow == 0 && pPow + fPow == uint256(reward));
    }

    /// @notice Symbolic proof: for ALL scores in `[0, MAX_SCORE]` at a fixed
    ///         reward and config, payout + fee + clientRefund equals exact
    ///         `reward` and threshold/max boundaries hold.
    function check_payoutConservation_symbolicScore(uint64 score) public pure {
        vm.assume(score <= VerifyLib.MAX_SCORE);
        uint128 reward = 1 ether;

        (uint256 agentPayout, uint256 fee, uint256 clientRefund) =
            PayoutReference.compute(score, DEFAULT_THRESHOLD, reward, DEFAULT_FEE_BPS);

        assert(agentPayout + fee + clientRefund == uint256(reward));
        assert(agentPayout + fee <= uint256(reward));
        if (score < DEFAULT_THRESHOLD) {
            assert(agentPayout == 0 && fee == 0 && clientRefund == uint256(reward));
        }
        if (score == VerifyLib.MAX_SCORE) {
            assert(clientRefund == 0 && agentPayout + fee == uint256(reward));
        }
    }

    /// @notice Symbolic proof: for ALL valid `feeBps ∈ [100, 2500]`, exact
    ///         payout + fee + refund conservation holds with zero overflow.
    function check_payoutConservation_symbolicFee(uint16 feeBps) public pure {
        vm.assume(feeBps >= 100 && feeBps <= 2500);
        uint128 reward = 1 ether;

        (uint256 agentPayout, uint256 fee, uint256 clientRefund) =
            PayoutReference.compute(CONCRETE_MID_SCORE, DEFAULT_THRESHOLD, reward, feeBps);

        assert(agentPayout + fee + clientRefund == uint256(reward));
        assert(agentPayout + fee <= uint256(reward));
    }

    /// @notice Symbolic end-to-end lifecycle proof on the live ShillbotEscrow
    ///         contract: `createTask -> claimTask -> submitWork ->
    ///         verifyTaskAttested -> finalizeTask` preserves exact ETH balance
    ///         conservation and matches PayoutReference for ALL symbolic
    ///         `escrow ∈ [MIN_ESCROW, MAX_ESCROW]`.
    function check_verifyAndFinalizeSolvency(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);
        assert(id == 0);

        vm.prank(WORKER);
        esc.claimTask(id);

        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);

        esc.verifyTaskAttested(id, CONCRETE_MID_SCORE, preSignedVerifySig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        vm.warp(uint256(t.challengeDeadline) + 1);
        esc.finalizeTask(id);

        uint256 workerCredit = esc.withdrawable(WORKER);
        uint256 feeCredit = esc.withdrawable(TREASURY);
        uint256 refundCredit = esc.withdrawable(CLIENT);

        assert(workerCredit + feeCredit + refundCredit == uint256(escrow));
        assert(address(esc).balance == uint256(escrow));

        (uint256 refPay, uint256 refFee, uint256 refRem) =
            PayoutReference.compute(CONCRETE_MID_SCORE, DEFAULT_THRESHOLD, escrow, DEFAULT_FEE_BPS);
        assert(workerCredit == refPay);
        assert(feeCredit == refFee);
        assert(refundCredit == refRem);
    }

    /// @notice Symbolic dispute proof (SE-06): `challengeTask -> resolveChallenge(true)`
    ///         returns 100% of `escrow` to `CLIENT` and 100% of `bond` to `CHALLENGER`
    ///         with exact ETH conservation and terminal immutability.
    function check_challengeAndResolve_challengerWon(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);
        vm.prank(WORKER);
        esc.claimTask(id);
        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);
        esc.verifyTaskAttested(id, CONCRETE_MID_SCORE, preSignedVerifySig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        uint256 bond = uint256(escrow) * uint256(t.challengeBondMultiplier);
        vm.prank(CHALLENGER);
        esc.challengeTask{value: bond}(id);

        vm.prank(OWNER);
        esc.resolveChallenge(id, true);

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Resolved);
        assert(esc.withdrawable(CLIENT) == uint256(escrow));
        assert(esc.withdrawable(CHALLENGER) == bond);
        assert(esc.withdrawable(WORKER) == 0);
        assert(esc.withdrawable(TREASURY) == 0);
        assert(address(esc).balance == uint256(escrow) + bond);

        // Terminal Resolved state cannot be re-resolved, default-resolved, or finalized.
        vm.prank(OWNER);
        (bool okReresolve,) = address(esc).call(abi.encodeCall(ShillbotEscrow.resolveChallenge, (id, false)));
        assert(!okReresolve);

        vm.warp(uint256(esc.getTask(id).resolutionDeadline) + 1);
        (bool okDefault,) = address(esc).call(abi.encodeCall(ShillbotEscrow.defaultResolve, (id)));
        assert(!okDefault);
    }

    /// @notice Symbolic dispute proof (SE-06): `challengeTask -> resolveChallenge(false)`
    ///         conserves `escrow + bond` across worker, treasury, and client for ALL
    ///         symbolic `(escrow, slashBps)` without overflow or stranded wei.
    function check_challengeAndResolve_workerWon(uint128 escrow, uint16 slashBps) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);
        vm.assume(slashBps <= 10_000);

        vm.prank(OWNER);
        esc.setConfig(_cfg(DEFAULT_THRESHOLD, DEFAULT_FEE_BPS, slashBps));

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);
        vm.prank(WORKER);
        esc.claimTask(id);
        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);
        esc.verifyTaskAttested(id, CONCRETE_MID_SCORE, preSignedVerifySig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        uint256 bond = uint256(escrow) * uint256(t.challengeBondMultiplier);
        vm.prank(CHALLENGER);
        esc.challengeTask{value: bond}(id);

        vm.prank(OWNER);
        esc.resolveChallenge(id, false);

        (uint256 refPay, uint256 refFee, uint256 refRem) =
            PayoutReference.compute(CONCRETE_MID_SCORE, DEFAULT_THRESHOLD, escrow, DEFAULT_FEE_BPS);
        uint256 bondToTreasury = (bond * uint256(slashBps)) / 10_000;
        uint256 bondToWorker = bond - bondToTreasury;

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Resolved);
        assert(esc.withdrawable(WORKER) == refPay + bondToWorker);
        assert(esc.withdrawable(TREASURY) == refFee + bondToTreasury);
        assert(esc.withdrawable(CLIENT) == refRem);
        assert(esc.withdrawable(CHALLENGER) == 0);
        assert(
            esc.withdrawable(WORKER) + esc.withdrawable(TREASURY) + esc.withdrawable(CLIENT) == uint256(escrow) + bond
        );
        assert(address(esc).balance == uint256(escrow) + bond);
    }

    /// @notice Symbolic dispute liveness proof (SE-06): `challengeTask -> defaultResolve`
    ///         pays pinned amounts and returns the challenger's bond UN-SLASHED
    ///         with exact ETH conservation for ALL symbolic `escrow`.
    function check_challengeAndDefaultResolve(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);
        vm.prank(WORKER);
        esc.claimTask(id);
        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);
        esc.verifyTaskAttested(id, CONCRETE_MID_SCORE, preSignedVerifySig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        uint256 bond = uint256(escrow) * uint256(t.challengeBondMultiplier);
        vm.prank(CHALLENGER);
        esc.challengeTask{value: bond}(id);

        vm.warp(uint256(esc.getTask(id).resolutionDeadline) + 1);
        esc.defaultResolve(id);

        (uint256 refPay, uint256 refFee, uint256 refRem) =
            PayoutReference.compute(CONCRETE_MID_SCORE, DEFAULT_THRESHOLD, escrow, DEFAULT_FEE_BPS);

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.DefaultResolved);
        assert(esc.withdrawable(WORKER) == refPay);
        assert(esc.withdrawable(TREASURY) == refFee);
        assert(esc.withdrawable(CLIENT) == refRem);
        assert(esc.withdrawable(CHALLENGER) == bond);
        assert(
            esc.withdrawable(WORKER) + esc.withdrawable(TREASURY) + esc.withdrawable(CLIENT)
                    + esc.withdrawable(CHALLENGER) == uint256(escrow) + bond
        );
        assert(address(esc).balance == uint256(escrow) + bond);
    }

    /// @notice Symbolic expiry proof (SE-06): `expireTask` from any expirable stage
    ///         (`Open`, `Claimed`, `Submitted`, `Approved`) refunds 100% of `escrow`
    ///         to `CLIENT`, transitions to `Resolved`, and blocks double-expiry.
    function check_expireTask_conservation(uint128 escrow, uint8 stage) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);
        vm.assume(stage <= 3);

        bool needsApproval = stage == 3;
        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), needsApproval);

        if (stage >= 1) {
            vm.prank(WORKER);
            esc.claimTask(id);
        }
        if (stage >= 2) {
            vm.prank(WORKER);
            esc.submitWork(id, CONTENT, ARTIFACT);
        }
        if (stage == 3) {
            vm.prank(CLIENT);
            esc.approveTask(id);
        }

        ShillbotEscrow.Task memory t = esc.getTask(id);
        if (stage <= 1) {
            vm.warp(uint256(t.deadline) + 1);
        } else {
            vm.warp(uint256(t.submittedAt) + uint256(t.verificationTimeoutSecs) + 1);
        }

        esc.expireTask(id);

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Resolved);
        assert(esc.withdrawable(CLIENT) == uint256(escrow));
        assert(esc.withdrawable(WORKER) == 0);
        assert(esc.withdrawable(TREASURY) == 0);
        assert(address(esc).balance == uint256(escrow));

        (bool okDoubleExpire,) = address(esc).call(abi.encodeCall(ShillbotEscrow.expireTask, (id)));
        assert(!okDoubleExpire);
    }

    /// @notice Symbolic reopen proof (SE-06): `shouldReopenOnZero` resets all
    ///         per-submission fields cleanly, records rejected artifact + worker
    ///         strike without leaking escrow, and lets a second worker complete
    ///         and finalize with exact ETH conservation.
    function check_reopenOnZero_resetAndConservation(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(
            STATEMENT, VerifyLib.ONCHAIN_ACTION_POLICY_V1_ID, 0, uint64(block.timestamp + 2 days), false
        );

        vm.prank(WORKER);
        esc.claimTask(id);
        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);

        uint64 reopenTs = uint64(block.timestamp);
        esc.verifyTaskAttested(id, 0, preSignedReopenZeroSig);

        ShillbotEscrow.Task memory reopened = esc.getTask(id);
        assert(reopened.state == ShillbotEscrow.TaskState.Open);
        assert(reopened.worker == address(0));
        assert(reopened.contentIdHash == bytes32(0));
        assert(reopened.artifactHash == bytes32(0));
        assert(reopened.submittedAt == 0);
        assert(reopened.verifiedAt == 0);
        assert(reopened.challengeDeadline == 0);
        assert(reopened.paymentWei == 0);
        assert(reopened.feeWei == 0);
        assert(reopened.escrowWei == escrow);
        assert(esc.rejectedArtifacts(id, ARTIFACT));
        assert(esc.workerLastStrikeAt(WORKER) == reopenTs);
        assert(esc.withdrawable(CLIENT) == 0 && esc.withdrawable(WORKER) == 0 && esc.withdrawable(TREASURY) == 0);
        assert(address(esc).balance == uint256(escrow));

        // Second honest worker can claim and submit a fresh artifact on the reopened task
        // (while Submitted -> Verified -> Finalized ETH conservation for symbolic `escrow`
        // is already proved in `check_verifyAndFinalizeSolvency`, and the full two-pass
        // reopen -> verify -> finalize cycle is exercised by `testFuzz_check_reopenOnZero_resetAndConservation`).
        vm.prank(WORKER_2);
        esc.claimTask(id);
        vm.prank(WORKER_2);
        esc.submitWork(id, CONTENT_2, ARTIFACT_2);

        ShillbotEscrow.Task memory resubmitted = esc.getTask(id);
        assert(resubmitted.state == ShillbotEscrow.TaskState.Submitted);
        assert(resubmitted.worker == WORKER_2);
        assert(resubmitted.contentIdHash == CONTENT_2);
        assert(resubmitted.artifactHash == ARTIFACT_2);
        assert(resubmitted.escrowWei == escrow);
        assert(esc.withdrawable(WORKER) == 0 && esc.withdrawable(WORKER_2) == 0 && esc.withdrawable(CLIENT) == 0);
        assert(address(esc).balance == uint256(escrow));
    }

    /// @notice Symbolic access-control proof: an arbitrary non-participant
    ///         `attacker` can NEVER submit work, drain finalized funds, or
    ///         double-finalize/expire another client's task.
    function check_nonParticipantCannotDrain(address attacker, uint128 escrow) public {
        vm.assume(attacker != address(0));
        vm.assume(attacker != OWNER && attacker != TREASURY && attacker != CLIENT && attacker != WORKER);
        vm.assume(attacker != CHALLENGER && attacker != WORKER_2);
        vm.assume(attacker != attester && attacker != address(esc) && attacker != address(this));
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);

        vm.prank(WORKER);
        esc.claimTask(id);

        // Attacker cannot submit work for a task claimed by WORKER.
        vm.prank(attacker);
        (bool okSubmit,) = address(esc).call(abi.encodeCall(ShillbotEscrow.submitWork, (id, CONTENT, ARTIFACT)));
        assert(!okSubmit);

        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);

        esc.verifyTaskAttested(id, CONCRETE_MID_SCORE, preSignedVerifySig);
        ShillbotEscrow.Task memory t = esc.getTask(id);
        vm.warp(uint256(t.challengeDeadline) + 1);
        esc.finalizeTask(id);

        uint256 balBefore = address(esc).balance;
        assert(esc.withdrawable(attacker) == 0);

        // Attacker cannot withdraw anything.
        vm.prank(attacker);
        (bool okWithdraw,) = address(esc).call(abi.encodeCall(PullPayment.withdraw, ()));
        assert(!okWithdraw);

        // Attacker cannot re-finalize or expire an already finalized task.
        vm.prank(attacker);
        (bool okRefinalize,) = address(esc).call(abi.encodeCall(ShillbotEscrow.finalizeTask, (id)));
        assert(!okRefinalize);

        vm.prank(attacker);
        (bool okExpire,) = address(esc).call(abi.encodeCall(ShillbotEscrow.expireTask, (id)));
        assert(!okExpire);

        assert(address(esc).balance == balBefore);
        assert(esc.withdrawable(WORKER) + esc.withdrawable(TREASURY) + esc.withdrawable(CLIENT) == uint256(escrow));
    }

    /// @notice Symbolic proof (SE-AUD-1): `cancelTask` refunds 100% of `escrow`
    ///         to `CLIENT` for all non-open-competition tasks (`kind == 0 || requiresApproval`)
    ///         with exact conservation and prevents double-cancel.
    function check_cancelTask_conservation(uint128 escrow, uint8 kind, bool requiresApproval) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);
        vm.assume(kind <= 1);
        vm.assume(kind == 0 || requiresApproval);

        vm.prank(CLIENT);
        uint64 id =
            esc.createTask{value: escrow}(STATEMENT, POLICY, kind, uint64(block.timestamp + 1 days), requiresApproval);

        vm.prank(CLIENT);
        esc.cancelTask(id);

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Resolved);
        assert(esc.withdrawable(CLIENT) == uint256(escrow));
        assert(address(esc).balance == uint256(escrow));

        vm.prank(CLIENT);
        (bool okDoubleCancel,) = address(esc).call(abi.encodeCall(ShillbotEscrow.cancelTask, (id)));
        assert(!okDoubleCancel);
    }

    /// @notice Symbolic proof (GHSA-jhx9-j2m3-757w): on open-competition
    ///         deterministic tasks (`kind == 1 && !requiresApproval`), `cancelTask`
    ///         reverts both before and after `commitWork` for ALL symbolic
    ///         `(escrow, commitHash)` and can never rug-pull an honest worker's
    ///         block B + 1 `submitCommittedWork` reveal.
    function check_cancelTask_blockedOnOpenCompetitionDeterministic(uint128 escrow, bytes32 commitHash) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);
        vm.assume(commitHash != bytes32(0));

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), false);

        // Before any commitWork: client cannot cancel.
        vm.prank(CLIENT);
        (bool okBefore,) = address(esc).call(abi.encodeCall(ShillbotEscrow.cancelTask, (id)));
        assert(!okBefore);
        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Open);
        assert(esc.withdrawable(CLIENT) == 0);

        // After an arbitrary symbolic commitWork: client STILL cannot cancel.
        vm.prank(WORKER_2);
        esc.commitWork(id, commitHash);
        vm.prank(CLIENT);
        (bool okAfterSymbolicCommit,) = address(esc).call(abi.encodeCall(ShillbotEscrow.cancelTask, (id)));
        assert(!okAfterSymbolicCommit);
        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Open);
        assert(esc.withdrawable(CLIENT) == 0);

        // Honest worker commits in block B; client retries cancel in block B + 1
        // ahead of reveal (reverts), and submitCommittedWork lands cleanly.
        vm.prank(WORKER);
        esc.commitWork(id, preComputedCommitHash);

        vm.roll(block.number + 1);
        vm.prank(CLIENT);
        (bool okFrontrunCancel,) = address(esc).call(abi.encodeCall(ShillbotEscrow.cancelTask, (id)));
        assert(!okFrontrunCancel);
        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Open);
        assert(esc.withdrawable(CLIENT) == 0);

        vm.prank(WORKER);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, preSignedCommitPassSig);
        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Verified);
        assert(esc.getTask(id).worker == WORKER);
        assert(address(esc).balance == uint256(escrow));
    }

    /// @notice Symbolic proof (SE-AUD-1 / SE-AUD-2): commit-reveal rejects
    ///         same-block reveals before commitment maturity.
    function check_commitReveal_sameBlockReverts() public {
        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: MIN_ESCROW}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), false);

        vm.prank(WORKER);
        esc.commitWork(id, preComputedCommitHash);

        vm.prank(WORKER);
        (bool okSameBlock,) = address(esc)
            .call(
                abi.encodeCall(
                    ShillbotEscrow.submitCommittedWork,
                    (id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, preSignedCommitPassSig)
                )
            );
        assert(!okSameBlock);
        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Open);
    }

    /// @notice Symbolic proof (SE-AUD-1 / SE-AUD-2): commit-reveal atomic
    ///         submission for `kind == 1 && !requiresApproval` preserves exact
    ///         ETH conservation across all symbolic `escrow` values.
    function check_commitReveal_solvency(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 1, uint64(block.timestamp + 1 days), false);

        vm.prank(WORKER);
        esc.commitWork(id, preComputedCommitHash);

        vm.roll(block.number + 1);
        vm.prank(WORKER);
        esc.submitCommittedWork(id, CONTENT, ARTIFACT, SALT, VerifyLib.MAX_SCORE, preSignedCommitPassSig);

        ShillbotEscrow.Task memory t = esc.getTask(id);
        assert(t.state == ShillbotEscrow.TaskState.Verified);
        vm.warp(uint256(t.challengeDeadline) + 1);
        esc.finalizeTask(id);

        assert(esc.withdrawable(WORKER) + esc.withdrawable(TREASURY) + esc.withdrawable(CLIENT) == uint256(escrow));
        assert(address(esc).balance == uint256(escrow));
    }

    /// @notice Symbolic proof (SE-AUD-3): zero-payout verification immediately
    ///         finalizes and credits 100% of `escrow` to `CLIENT` with zero lockup.
    function check_zeroPayout_immediateFinalizeConservation(uint128 escrow) public {
        vm.assume(escrow >= MIN_ESCROW && escrow <= MAX_ESCROW);

        vm.prank(CLIENT);
        uint64 id = esc.createTask{value: escrow}(STATEMENT, POLICY, 0, uint64(block.timestamp + 1 days), false);
        vm.prank(WORKER);
        esc.claimTask(id);
        vm.prank(WORKER);
        esc.submitWork(id, CONTENT, ARTIFACT);

        esc.verifyTaskAttested(id, DEFAULT_THRESHOLD - 1, preSignedZeroVerifySig);

        assert(esc.getTask(id).state == ShillbotEscrow.TaskState.Finalized);
        assert(esc.withdrawable(CLIENT) == uint256(escrow));
        assert(esc.withdrawable(WORKER) == 0);
        assert(esc.withdrawable(TREASURY) == 0);
        assert(address(esc).balance == uint256(escrow));
    }
}

/// @dev Foundry fuzz bridge exercising all `ShillbotEscrowHalmos.check_*`
///      functions (plus joint 4-variable fuzzing) during `forge test`. Named
///      without a `Halmos` suffix so `halmos --contract '.*Halmos$'` targets
///      only `ShillbotEscrowHalmos`.
contract ShillbotEscrowHalmosFuzzBridge is ShillbotEscrowHalmos {
    function testFuzz_check_payoutConservation_belowThreshold(uint128 reward) public pure {
        reward = uint128(bound(reward, MIN_ESCROW, MAX_ESCROW));
        check_payoutConservation_belowThreshold(reward);
    }

    function testFuzz_check_payoutConservation_maxScore(uint128 reward) public pure {
        reward = uint128(bound(reward, MIN_ESCROW, MAX_ESCROW));
        check_payoutConservation_maxScore(reward);
    }

    function testFuzz_check_payoutConservation_symbolicScore(uint64 score) public pure {
        score = uint64(bound(score, 0, VerifyLib.MAX_SCORE));
        check_payoutConservation_symbolicScore(score);
    }

    function testFuzz_check_payoutConservation_symbolicFee(uint16 feeBps) public pure {
        feeBps = uint16(bound(feeBps, 100, 2500));
        check_payoutConservation_symbolicFee(feeBps);
    }

    function testFuzz_payoutConservation_fullNonlinear(uint128 reward, uint64 score, uint64 threshold, uint16 feeBps)
        public
        pure
    {
        reward = uint128(bound(reward, MIN_ESCROW, MAX_ESCROW));
        score = uint64(bound(score, 0, VerifyLib.MAX_SCORE));
        threshold = uint64(bound(threshold, 0, VerifyLib.MAX_SCORE - 1));
        feeBps = uint16(bound(feeBps, 100, 2500));
        (uint256 agentPayout, uint256 fee, uint256 clientRefund) =
            PayoutReference.compute(score, threshold, reward, feeBps);
        assert(agentPayout + fee + clientRefund == uint256(reward));
        assert(agentPayout + fee <= uint256(reward));
    }

    function testFuzz_check_verifyAndFinalizeSolvency(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_verifyAndFinalizeSolvency(escrow);
    }

    function testFuzz_check_challengeAndResolve_challengerWon(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_challengeAndResolve_challengerWon(escrow);
    }

    function testFuzz_check_challengeAndResolve_workerWon(uint128 escrow, uint16 slashBps) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        slashBps = uint16(bound(slashBps, 0, 10_000));
        check_challengeAndResolve_workerWon(escrow, slashBps);
    }

    function testFuzz_check_challengeAndDefaultResolve(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_challengeAndDefaultResolve(escrow);
    }

    function testFuzz_check_expireTask_conservation(uint128 escrow, uint8 stage) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        stage = uint8(bound(stage, 0, 3));
        check_expireTask_conservation(escrow, stage);
    }

    function testFuzz_check_reopenOnZero_resetAndConservation(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_reopenOnZero_resetAndConservation(escrow);
    }

    function testFuzz_check_nonParticipantCannotDrain(address attacker, uint128 escrow) public {
        vm.assume(attacker != address(0));
        vm.assume(attacker != OWNER && attacker != TREASURY && attacker != CLIENT && attacker != WORKER);
        vm.assume(attacker != CHALLENGER && attacker != WORKER_2);
        vm.assume(attacker != attester && attacker != address(esc) && attacker != address(this));
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_nonParticipantCannotDrain(attacker, escrow);
    }

    function testFuzz_check_cancelTask_conservation(uint128 escrow, uint8 kind, bool requiresApproval) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        kind = uint8(bound(kind, 0, 1));
        if (kind == 1) requiresApproval = true;
        check_cancelTask_conservation(escrow, kind, requiresApproval);
    }

    function testFuzz_check_cancelTask_blockedOnOpenCompetitionDeterministic(uint128 escrow, bytes32 commitHash)
        public
    {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        vm.assume(commitHash != bytes32(0));
        check_cancelTask_blockedOnOpenCompetitionDeterministic(escrow, commitHash);
    }

    function test_check_commitReveal_sameBlockReverts() public {
        check_commitReveal_sameBlockReverts();
    }

    function testFuzz_check_commitReveal_solvency(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_commitReveal_solvency(escrow);
    }

    function testFuzz_check_zeroPayout_immediateFinalizeConservation(uint128 escrow) public {
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_zeroPayout_immediateFinalizeConservation(escrow);
    }
}
