// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {ShillbotEscrow} from "../../src/ShillbotEscrow.sol";
import {VerifyLib} from "../../src/VerifyLib.sol";
import {PullPayment} from "../../src/base/PullPayment.sol";
import {PayoutReference} from "../helpers/PayoutReference.sol";

/// @title ShillbotEscrowHalmos — symbolic verification proofs for Halmos (`check_*`)
/// @notice Uses standard typed symbolic function parameters (zero extra Halmos
///         cheatcode dependencies) so both `halmos --contract 'Halmos$'` and
///         Foundry (`forge test`) compile and validate these properties cleanly.
contract ShillbotEscrowHalmos is Test {
    ShillbotEscrow internal esc;

    uint256 internal constant ATTESTER_PK = 0xA77E57;
    address internal constant OWNER = address(0x1001);
    address internal constant TREASURY = address(0x1002);
    address internal constant CLIENT = address(0x1003);
    address internal constant WORKER = address(0x1004);

    bytes32 internal constant CHAIN_TAG = keccak256("eip155:84532");
    bytes32 internal constant STATEMENT = keccak256("halmos-statement");
    bytes32 internal constant POLICY = keccak256("halmos-policy");
    bytes32 internal constant CONTENT = keccak256("halmos-content");
    bytes32 internal constant ARTIFACT = keccak256("halmos-artifact");

    uint64 internal constant CONCRETE_MID_SCORE = 600_000;
    uint128 internal constant MIN_ESCROW = 0.001 ether;
    uint128 internal constant MAX_ESCROW = 100 ether;

    address internal attester;
    bytes internal preSignedVerifySig;

    function setUp() public {
        vm.warp(1_765_000_000);
        attester = vm.addr(ATTESTER_PK);
        esc = new ShillbotEscrow(CHAIN_TAG, OWNER, _cfg(200_000, 1000));
        vm.deal(CLIENT, 1000 ether);

        // The attestation digest depends ONLY on (CHAIN_TAG, esc, taskId=0,
        // verificationKind=0, STATEMENT, POLICY, ARTIFACT, score) — NEVER on
        // escrowWei, qualityThreshold, or protocolFeeBps. Pre-signing the
        // concrete digest lets Halmos evaluate `ecrecover` concretely while
        // keeping all economic parameters 100% symbolic!
        bytes32 digest = VerifyLib.attestationDigest(
            CHAIN_TAG,
            bytes32(uint256(uint160(address(esc)))),
            0,
            VerifyLib.Descriptor(0, STATEMENT, POLICY, ARTIFACT),
            CONCRETE_MID_SCORE
        );
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(ATTESTER_PK, digest);
        preSignedVerifySig = abi.encodePacked(r, s, v);
    }

    function _cfg(uint64 threshold, uint16 feeBps) internal view returns (ShillbotEscrow.Config memory) {
        return ShillbotEscrow.Config({
            attesterSigner: attester,
            treasury: TREASURY,
            protocolFeeBps: feeBps,
            qualityThreshold: threshold,
            challengeWindowSecs: 3600,
            disputeWindowSecs: 1 days,
            verificationTimeoutSecs: 2 days,
            challengeBondMultiplier: 2,
            bondSlashTreasuryBps: 5000,
            minEscrowWei: MIN_ESCROW,
            maxEscrowWei: MAX_ESCROW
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

    /// @notice Symbolic access-control proof: an arbitrary non-participant
    ///         `attacker` can NEVER submit work, drain finalized funds, or
    ///         double-finalize/expire another client's task.
    function check_nonParticipantCannotDrain(address attacker, uint128 escrow) public {
        vm.assume(attacker != address(0));
        vm.assume(attacker != OWNER && attacker != TREASURY && attacker != CLIENT && attacker != WORKER);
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

    function testFuzz_check_nonParticipantCannotDrain(address attacker, uint128 escrow) public {
        vm.assume(attacker != address(0));
        vm.assume(attacker != OWNER && attacker != TREASURY && attacker != CLIENT && attacker != WORKER);
        vm.assume(attacker != attester && attacker != address(esc) && attacker != address(this));
        escrow = uint128(bound(escrow, MIN_ESCROW, MAX_ESCROW));
        check_nonParticipantCannotDrain(attacker, escrow);
    }
}
