// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Script} from "forge-std/Script.sol";
import {console2} from "forge-std/console2.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";

/// @notice Deploy a fresh CrossChainGame implementation and point an
///         EXISTING proxy at it, preserving all state (poolBalance, matches, claims).
///         When `LOCK_OPERATOR` is set to a non-zero address, atomically configures
///         the dedicated watchtower via `upgradeToAndCall` in the same transaction
///         so there is never a post-upgrade window with `lockOperator == address(0)` (B1).
contract UpgradeCrossChainGameScript is Script {
    function run() external returns (address implementation) {
        address proxy = vm.envAddress("XCHAIN_PROXY");
        require(proxy.code.length > 0, "XCHAIN_PROXY has no code");

        string memory lockOpRaw = vm.envOr("LOCK_OPERATOR", string(""));
        address lockOp = bytes(lockOpRaw).length > 0 ? vm.parseAddress(lockOpRaw) : address(0);
        bytes memory initData =
            lockOp != address(0) ? abi.encodeCall(CrossChainGame.setLockOperator, (lockOp)) : bytes("");

        vm.startBroadcast();
        CrossChainGame impl = new CrossChainGame();
        CrossChainGame(payable(proxy)).upgradeToAndCall(address(impl), initData);
        vm.stopBroadcast();

        console2.log("proxy         ", proxy);
        console2.log("implementation", address(impl));
        console2.log("lockOperator  ", lockOp);
        return address(impl);
    }
}
