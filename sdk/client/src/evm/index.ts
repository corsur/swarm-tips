// Product-agnostic EVM frontend primitives shared across
// Swarm Tips frontends (coordination-game today; a future shillbot EVM flow
// just adds this package as a dependency + brings its own ABI/flow).
export { signDigest, signDigestForRelay } from "./sign.js";
export {
  sendUnsignedCall,
  sendContractCall,
  type UnsignedEvmCall,
  type CallSender,
} from "./tx.js";
export {
  buildWagmiConfig,
  selectConnectors,
  getEvmTestWalletKey,
  getEvmRpcOverride,
  type ChainWithRpcs,
  type WagmiConfigOpts,
} from "./wallet.js";
export {
  pinnedGameReader,
  sendConfirmedTx,
  type FallbackReader,
  type PinnedReader,
  type TxSender,
} from "../coordination-game/evm/transactions.js";
