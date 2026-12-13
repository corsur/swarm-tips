// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {SeasonPot} from "../src/SeasonPot.sol";

/// @dev Concrete ETH-backed shell over abstract `SeasonPot` for standalone
///      stateful invariant verification of season deposits, merkle prize
///      claims, unallocated surplus recovery, and solvency bounds.
contract SeasonPotInvariantHarness is SeasonPot {
    function startSeason(uint256 id, uint64 durationSecs) external {
        _startSeason(id, durationSecs);
    }

    function accrueTo(uint256 seasonId) external payable {
        require(seasons[seasonId].startTime != 0, "season missing");
        _accrueTo(seasonId, msg.value);
    }

    function recordResultFor(uint256 seasonId, address p1, address p2, bool w1, bool w2) external {
        _recordResultFor(seasonId, p1, p2, w1, w2);
    }

    function finalizeSeason(uint256 seasonId, bytes32 root, uint256 totalWei) external {
        _finalizeSeason(seasonId, root, totalWei);
    }

    function claim(uint256 seasonId, uint256 amount, bytes32[] calldata proof) external returns (uint256) {
        uint256 owed = _claim(seasonId, msg.sender, amount, proof);
        (bool ok,) = payable(msg.sender).call{value: owed}("");
        require(ok, "claim transfer failed");
        return owed;
    }

    function sweep(uint256 seasonId, address payable to) external returns (uint256) {
        uint256 amt = _sweepUnclaimed(seasonId);
        (bool ok,) = to.call{value: amt}("");
        require(ok, "sweep transfer failed");
        return amt;
    }
}

contract SeasonPotHandler is Test {
    SeasonPotInvariantHarness public pot;

    address public alice = makeAddr("spAlice");
    address public bob = makeAddr("spBob");
    address public carol = makeAddr("spCarol");
    address public dave = makeAddr("spDave");
    address payable public sweepSink = payable(makeAddr("spSweepSink"));

    struct MerklePlan {
        bool finalized;
        uint256[4] amounts;
        bytes32[4] leaves;
    }

    mapping(uint256 => MerklePlan) public plans;
    uint256 public maxSeasonId = 1;
    uint256 public totalDeposited;
    uint256 public totalClaimed;
    uint256 public totalSwept;

    constructor(SeasonPotInvariantHarness pot_) {
        pot = pot_;
        vm.deal(address(this), 1e30);
    }

    function _players() internal view returns (address[4] memory) {
        return [alice, bob, carol, dave];
    }

    function _node(bytes32 a, bytes32 b) internal pure returns (bytes32) {
        return
            a <= b ? keccak256(abi.encodePacked(bytes1(0x01), a, b)) : keccak256(abi.encodePacked(bytes1(0x01), b, a));
    }

    function startSeason(uint64 durationSeed) external {
        if (maxSeasonId >= 8) return;
        uint64 dur = uint64(bound(durationSeed, pot.MIN_SEASON_DURATION_SECS(), 30 days));
        maxSeasonId++;
        pot.startSeason(maxSeasonId, dur);
    }

    function accrueDeposit(uint256 seasonSeed, uint96 amtSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        (,, bool finalized,,,,) = pot.seasons(sid);
        if (finalized) return;
        uint256 amt = bound(amtSeed, 1 wei, 5 ether);
        pot.accrueTo{value: amt}(sid);
        totalDeposited += amt;
    }

    function recordGame(uint256 seasonSeed, uint256 p1Seed, uint256 p2Seed, bool w1, bool w2) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        address[4] memory ps = _players();
        uint256 i1 = bound(p1Seed, 0, 3);
        uint256 i2 = bound(p2Seed, 0, 3);
        if (i1 == i2) i2 = (i1 + 1) % 4;
        pot.recordResultFor(sid, ps[i1], ps[i2], w1, w2);
    }

    function finalizeSeason(uint256 seasonSeed, uint16 allocBpsSeed, uint16 w0Seed, uint16 w1Seed, uint16 w2Seed)
        external
    {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        (uint64 startTime, uint64 endTime, bool finalized,, uint256 accruedWei,,) = pot.seasons(sid);
        if (startTime == 0 || finalized || block.timestamp <= endTime) return;

        uint256 allocBps = bound(allocBpsSeed, 0, 10_000);
        uint256 totalWei = (accruedWei * allocBps) / 10_000;

        // Partition totalWei across 4 leaves without exceeding totalWei.
        uint256 a0 = (totalWei * bound(w0Seed, 0, 3_000)) / 10_000;
        uint256 a1 = (totalWei * bound(w1Seed, 0, 3_000)) / 10_000;
        uint256 a2 = (totalWei * bound(w2Seed, 0, 3_000)) / 10_000;
        uint256 a3 = totalWei - a0 - a1 - a2;

        address[4] memory ps = _players();
        bytes32[4] memory leaves =
            [pot.leafFor(ps[0], a0), pot.leafFor(ps[1], a1), pot.leafFor(ps[2], a2), pot.leafFor(ps[3], a3)];
        bytes32 left = _node(leaves[0], leaves[1]);
        bytes32 right = _node(leaves[2], leaves[3]);
        bytes32 root = _node(left, right);

        pot.finalizeSeason(sid, root, totalWei);
        plans[sid] = MerklePlan({finalized: true, amounts: [a0, a1, a2, a3], leaves: leaves});
    }

    function _proofFor(uint256 sid, uint256 idx) internal view returns (bytes32[] memory proof) {
        bytes32[4] memory leaves = plans[sid].leaves;
        proof = new bytes32[](2);
        if (idx == 0) {
            proof[0] = leaves[1];
            proof[1] = _node(leaves[2], leaves[3]);
        } else if (idx == 1) {
            proof[0] = leaves[0];
            proof[1] = _node(leaves[2], leaves[3]);
        } else if (idx == 2) {
            proof[0] = leaves[3];
            proof[1] = _node(leaves[0], leaves[1]);
        } else {
            proof[0] = leaves[2];
            proof[1] = _node(leaves[0], leaves[1]);
        }
    }

    function claim(uint256 seasonSeed, uint256 playerSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        if (!plans[sid].finalized) return;
        uint256 idx = bound(playerSeed, 0, 3);
        address player = _players()[idx];
        uint256 amt = plans[sid].amounts[idx];
        if (amt == 0) return;

        (,, bool finalized,,,, uint256 remainingWei) = pot.seasons(sid);
        if (!finalized || amt > remainingWei) return;

        (, uint64 games, bool alreadyClaimed) = pot.records(sid, player);
        if (alreadyClaimed || games < pot.MIN_GAMES_FOR_PAYOUT()) return;

        bytes32[] memory proof = _proofFor(sid, idx);
        vm.prank(player);
        uint256 paid = pot.claim(sid, amt, proof);
        assertEq(paid, amt, "paid amount must equal merkle entitlement");
        totalClaimed += paid;
    }

    function attemptDoubleClaim(uint256 seasonSeed, uint256 playerSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        if (!plans[sid].finalized) return;
        uint256 idx = bound(playerSeed, 0, 3);
        address player = _players()[idx];
        uint256 amt = plans[sid].amounts[idx];
        if (amt == 0) return;

        (,, bool alreadyClaimed) = pot.records(sid, player);
        if (!alreadyClaimed) return;

        bytes32[] memory proof = _proofFor(sid, idx);
        vm.prank(player);
        try pot.claim(sid, amt, proof) {
            revert("double claim must never succeed");
        } catch (bytes memory err) {
            assertEq(bytes4(err), SeasonPot.AlreadyClaimed.selector, "double claim must revert AlreadyClaimed");
        }
    }

    function sweep(uint256 seasonSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        (, uint64 endTime, bool finalized,, uint256 accruedWei, uint256 prizeWei, uint256 remainingWei) =
            pot.seasons(sid);
        uint64 graceAnchor = pot.seasonFinalizedAt(sid);
        if (graceAnchor == 0) graceAnchor = endTime;
        if (!finalized || block.timestamp <= uint256(graceAnchor) + pot.UNCLAIMED_GRACE_SECS()) return;
        uint256 unalloc = accruedWei > prizeWei ? accruedWei - prizeWei : 0;
        if (remainingWei + unalloc == 0) return;

        uint256 swept = pot.sweep(sid, sweepSink);
        totalSwept += swept;
    }

    function warp(uint256 secsSeed) external {
        vm.warp(block.timestamp + bound(secsSeed, 1 hours, 35 days));
    }
}

/// @notice Stateful invariant suite for SeasonPot:
///         proves strict balance solvency (`balance >= unclaimed` and exact
///         accounting reconciliation), ETH conservation, per-season bounds, and
///         player eligibility monotonicity across concurrent seasons.
contract SeasonPotInvariantTest is Test {
    SeasonPotInvariantHarness internal pot;
    SeasonPotHandler internal handler;

    function setUp() public {
        vm.warp(1_765_000_000);
        pot = new SeasonPotInvariantHarness();
        pot.startSeason(1, 7 days);
        handler = new SeasonPotHandler(pot);
        targetContract(address(handler));
    }

    function invariant_solvencyAndExactBalance() public view {
        uint256 totalRemaining;
        uint256 totalTracked;
        uint256 maxSid = handler.maxSeasonId();
        for (uint256 sid = 1; sid <= maxSid; sid++) {
            (,,,, uint256 accruedWei, uint256 prizeWei, uint256 remainingWei) = pot.seasons(sid);
            totalRemaining += remainingWei;
            totalTracked += remainingWei + (accruedWei - prizeWei);
        }
        assertGe(address(pot).balance, totalRemaining, "pot balance must always cover all unclaimed prizes");
        assertEq(address(pot).balance, totalTracked, "pot balance must reconcile exactly across all seasons");
    }

    function invariant_ethConservation() public view {
        assertEq(
            handler.totalDeposited(),
            handler.totalClaimed() + handler.totalSwept() + address(pot).balance,
            "every accrued wei must be claimed, swept, or held in the pot"
        );
    }

    function invariant_seasonBoundsAndPlayerMonotonicity() public view {
        address[4] memory ps = [handler.alice(), handler.bob(), handler.carol(), handler.dave()];
        uint256 maxSid = handler.maxSeasonId();
        for (uint256 sid = 1; sid <= maxSid; sid++) {
            (
                uint64 startTime,
                uint64 endTime,
                bool finalized,,
                uint256 accruedWei,
                uint256 prizeWei,
                uint256 remainingWei
            ) = pot.seasons(sid);
            assertGt(startTime, 0);
            uint64 dur = endTime - startTime;
            assertGe(dur, pot.MIN_SEASON_DURATION_SECS());
            assertLe(dur, pot.MAX_SEASON_DURATION_SECS());
            assertLe(prizeWei, accruedWei);
            assertLe(remainingWei, prizeWei);

            for (uint256 i = 0; i < 4; i++) {
                (uint64 wins, uint64 games, bool claimed) = pot.records(sid, ps[i]);
                assertLe(wins, games, "wins must never exceed games played");
                if (claimed) {
                    assertTrue(finalized, "claimed record requires finalized season");
                    assertGe(games, pot.MIN_GAMES_FOR_PAYOUT(), "claimed record requires >= MIN_GAMES_FOR_PAYOUT");
                }
            }
        }
    }
}
