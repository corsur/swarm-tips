#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

//! Unsigned EVM transaction builders for the CrossChainGame, CoordinationGame,
//! and ShillbotEscrow contracts. (The crate doc used to name only
//! CrossChainGame; same-chain play and the Shillbot escrow were added later.)
//!
//! Mirrors the non-custodial `game-chain` pattern: the backend builds an
//! unsigned EIP-1559 transaction, the agent/operator signs it client-side,
//! and the backend submits the raw bytes. This crate never holds a key.
//!
//! The certificate structs are bound via `sol!` so their ABI encoding is
//! the EVM-side counterpart of `chain_core::cert_schema`; the canonical
//! signing digest itself is produced by chain-core (shared across chains).
//!
//! Pure calldata builder: no RPC, no signer. The backend owns submission.

use alloy_primitives::{Address, Bytes, U256};
use alloy_sol_types::{sol, SolCall};

sol! {
    /// One settlement leg. Field order matches CertLib.sol / cert_schema.rs.
    #[derive(Debug)]
    struct Leg {
        bytes32 chainTag;
        bytes32 contractId;
        bytes32 player;
        address sessionKey;
        uint128 stake;
        uint128 tranche;
    }

    #[derive(Debug)]
    struct MatchLiveCert {
        bytes32 matchId;
        uint64 tournamentId;
        bytes32 matchupCommitment;
        Leg legA;
        Leg legB;
        uint64 quoteTimestamp;
        uint32 quoteMaxAgeSecs;
        uint64 matchDeadline;
        uint32 claimWindowSecs;
        uint8 aIsP1;
    }

    #[derive(Debug)]
    struct OutcomeCert {
        bytes32 matchId;
        bytes32 matchLiveDigest;
        uint8 outcomeKind;
        uint8 stepCount;
        uint8 p1Guess;
        uint8 p2Guess;
        uint8 firstCommitter;
        uint8 matchupType;
        bytes32 transcriptHash;
    }

    #[derive(Debug)]
    struct Checkpoint {
        bytes32 matchLiveDigest;
        uint8 stepCount;
        bytes32 p1Commit;
        bytes32 p2Commit;
        uint8 p1Guess;
        uint8 p2Guess;
        uint8 firstCommitter;
        uint8 matchupType;
        bytes32 transcriptHash;
        bytes32 rMatchup;
    }

    /// The subset of CrossChainGame the backend builds transactions for.
    interface CrossChainGame {
        function createMatch(
            bytes32 matchId,
            address sessionKey,
            address counterSessionKey,
            bool playerIsP1,
            uint64 fundDeadline,
            uint64 matchDeadline,
            bytes operatorSig
        ) external payable;

        function lockTranche(MatchLiveCert cert, bytes operatorSig) external;

        function settle(
            MatchLiveCert cert,
            OutcomeCert oc,
            bytes[3] liveSigs,
            bytes[3] ocSigs
        ) external;

        function openClaim(
            MatchLiveCert cert,
            Checkpoint cp,
            bytes[3] liveSigs,
            bytes[2] cpSigs
        ) external;

        function supersedeClaim(
            MatchLiveCert cert,
            Checkpoint cp,
            bytes[2] cpSigs
        ) external;

        function submitEquivocationProof(
            MatchLiveCert cert,
            Checkpoint cpA,
            Checkpoint cpB,
            bytes sigA,
            bytes sigB
        ) external;

        function proveLocalEquivocation(
            bytes32 matchId,
            Checkpoint cpA,
            Checkpoint cpB,
            bytes sigA,
            bytes sigB
        ) external;

        function settleClaim(bytes32 matchId) external;

        function refundNoCert(bytes32 matchId) external;
        function refundTimeout(bytes32 matchId) external;

        function poolDeposit() external payable;
    }

    /// The subset of the same-chain CoordinationGame the backend builds
    /// transactions for (EVM-vs-EVM play; both stakes escrow here, so there is
    /// no operator float pool — the winner is paid from the pot directly).
    interface CoordinationGame {
        function createGame(bytes32 gameId, bytes32 matchupCommitment, bytes operatorSig, address player) external payable;
        function joinGame(bytes32 gameId, address player, bytes operatorSig) external payable;
        function cancelPending(bytes32 gameId) external;
        function commitGuess(bytes32 gameId, bytes32 commitment) external;
        function revealGuess(bytes32 gameId, bytes32 r, bytes32 rMatchup) external;
        function resolveTimeout(bytes32 gameId) external;
        function withdraw() external;
    }

    /// The Shillbot task-escrow lifecycle (evm/src/ShillbotEscrow.sol). The
    /// attester signature inside `verifyTaskAttested` is the only trust gate;
    /// every builder below is permissionless or caller-authorized on-chain.
    interface IShillbotEscrow {
        function createTask(
            bytes32 statementCommitment,
            bytes32 policyId,
            uint8 verificationKind,
            uint64 deadline,
            bool requiresApproval
        ) external payable returns (uint64);

        function claimTask(uint64 taskId) external;
        function cancelTask(uint64 taskId) external;
        function reclaimExpiredClaim(uint64 taskId) external;
        function commitWork(uint64 taskId, bytes32 commitHash) external;
        function submitCommittedWork(
            uint64 taskId,
            bytes32 contentIdHash,
            bytes32 artifactHash,
            bytes32 salt,
            uint64 score,
            bytes sig
        ) external;
        function submitWork(uint64 taskId, bytes32 contentIdHash, bytes32 artifactHash) external;
        function approveTask(uint64 taskId) external;
        function verifyTaskAttested(uint64 taskId, uint64 score, bytes sig) external;
        function challengeTask(uint64 taskId) external payable;
        function finalizeTask(uint64 taskId) external;
        function defaultResolve(uint64 taskId) external;
        function expireTask(uint64 taskId) external;
        function withdraw() external;
    }
}

/// An EVM call the caller must wrap in a transaction, sign, and submit.
/// `value` is the native ETH the call sends (stake / pool deposit), zero for
/// non-payable calls. The backend fills gas/nonce/chainId at submit time.
#[derive(Debug, Clone)]
pub struct UnsignedEvmCall {
    pub to: Address,
    pub data: Bytes,
    pub value: U256,
}

fn call(contract: Address, data: Vec<u8>, value: U256) -> UnsignedEvmCall {
    UnsignedEvmCall {
        to: contract,
        data: data.into(),
        value,
    }
}

impl UnsignedEvmCall {
    /// `(to, data, value)` as client-ready strings: `to` and `data` are
    /// `0x`-hex, `value` is decimal wei (lossless — wei exceeds JSON's safe
    /// integer range). Lets callers (e.g. the MCP server) relay an unsigned
    /// call without depending on alloy types.
    pub fn to_hex_parts(&self) -> (String, String, String) {
        (
            self.to.to_string(),
            self.data.to_string(),
            self.value.to_string(),
        )
    }
}

/// Byte-array variant of [`build_create_match`] for callers that hold raw
/// 20/32-byte addresses (e.g. parsed from a relay payload) and don't want an
/// alloy dependency. Addresses are taken as their raw 20 bytes.
#[allow(clippy::too_many_arguments)]
pub fn build_create_match_parts(
    contract: [u8; 20],
    match_id: [u8; 32],
    session_key: [u8; 20],
    counter_session_key: [u8; 20],
    player_is_p1: bool,
    fund_deadline: u64,
    match_deadline: u64,
    operator_sig: [u8; 65],
    stake_wei: u128,
) -> UnsignedEvmCall {
    build_create_match(
        Address::from(contract),
        match_id,
        Address::from(session_key),
        Address::from(counter_session_key),
        player_is_p1,
        fund_deadline,
        match_deadline,
        operator_sig,
        stake_wei,
    )
}

/// Build an unsigned `createMatch` call. The player signs and submits it;
/// `stake_wei` is sent as native ETH.
#[allow(clippy::too_many_arguments)]
pub fn build_create_match(
    contract: Address,
    match_id: [u8; 32],
    session_key: Address,
    counter_session_key: Address,
    player_is_p1: bool,
    fund_deadline: u64,
    match_deadline: u64,
    operator_sig: [u8; 65],
    stake_wei: u128,
) -> UnsignedEvmCall {
    let data = CrossChainGame::createMatchCall {
        matchId: match_id.into(),
        sessionKey: session_key,
        counterSessionKey: counter_session_key,
        playerIsP1: player_is_p1,
        fundDeadline: fund_deadline,
        matchDeadline: match_deadline,
        operatorSig: operator_sig.to_vec().into(),
    }
    .abi_encode();
    call(contract, data, U256::from(stake_wei))
}

/// Fallible variant of [`build_create_match`] that validates `operator_sig`
/// via [`validate_eth_signature`] before ABI-encoding (`LOW-05`).
#[allow(clippy::too_many_arguments)]
pub fn try_build_create_match(
    contract: Address,
    match_id: [u8; 32],
    session_key: Address,
    counter_session_key: Address,
    player_is_p1: bool,
    fund_deadline: u64,
    match_deadline: u64,
    operator_sig: [u8; 65],
    stake_wei: u128,
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&operator_sig)?;
    Ok(build_create_match(
        contract,
        match_id,
        session_key,
        counter_session_key,
        player_is_p1,
        fund_deadline,
        match_deadline,
        operator_sig,
        stake_wei,
    ))
}

/// Fallible byte-array variant of [`build_create_match_parts`] validating
/// `operator_sig` via [`validate_eth_signature`] (`LOW-05`).
#[allow(clippy::too_many_arguments)]
pub fn try_build_create_match_parts(
    contract: [u8; 20],
    match_id: [u8; 32],
    session_key: [u8; 20],
    counter_session_key: [u8; 20],
    player_is_p1: bool,
    fund_deadline: u64,
    match_deadline: u64,
    operator_sig: [u8; 65],
    stake_wei: u128,
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_create_match(
        Address::from(contract),
        match_id,
        Address::from(session_key),
        Address::from(counter_session_key),
        player_is_p1,
        fund_deadline,
        match_deadline,
        operator_sig,
        stake_wei,
    )
}

/// Build an unsigned permissionless `lockTranche` call. The caller submits and
/// pays gas; authorization is `operator_sig` — the operator's match-live
/// signature over the cert (relayed at pairing, no new operator action). The
/// locked amount is `cert.legB.tranche`, so the operator commits the exact
/// tranche by signing the cert.
pub fn build_lock_tranche(
    contract: Address,
    cert: MatchLiveCert,
    operator_sig: [u8; 65],
) -> UnsignedEvmCall {
    let data = CrossChainGame::lockTrancheCall {
        cert,
        operatorSig: operator_sig.to_vec().into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Fallible variant of [`build_lock_tranche`] validating `operator_sig` via
/// [`validate_eth_signature`] before ABI-encoding (`LOW-05`).
pub fn try_build_lock_tranche(
    contract: Address,
    cert: MatchLiveCert,
    operator_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&operator_sig)?;
    Ok(build_lock_tranche(contract, cert, operator_sig))
}

/// Raw (alloy-free) cert leg for callers — e.g. the MCP server — that hold bytes
/// parsed from a relay payload and don't depend on alloy types. `contract`/
/// `player` are 32-byte cert words (EVM addresses left-padded); `session_key` is
/// the 20-byte eth-address form.
#[derive(Debug, Clone)]
pub struct LegParts {
    pub chain_tag: [u8; 32],
    pub contract: [u8; 32],
    pub player: [u8; 32],
    pub session_key: [u8; 20],
    pub stake: u128,
    pub tranche: u128,
}

/// Raw (alloy-free) match-live cert — the `lockTranche` calldata input for
/// callers holding payload bytes. Leg A is Solana, leg B is EVM (canonical order).
#[derive(Debug, Clone)]
pub struct CertParts {
    pub match_id: [u8; 32],
    pub tournament_id: u64,
    pub matchup_commitment: [u8; 32],
    pub leg_a: LegParts,
    pub leg_b: LegParts,
    pub quote_timestamp: u64,
    pub quote_max_age_secs: u32,
    pub match_deadline: u64,
    pub claim_window_secs: u32,
    pub a_is_p1: u8,
}

impl LegParts {
    fn to_sol(&self) -> Leg {
        Leg {
            chainTag: self.chain_tag.into(),
            contractId: self.contract.into(),
            player: self.player.into(),
            sessionKey: Address::from(self.session_key),
            stake: self.stake,
            tranche: self.tranche,
        }
    }
}

impl CertParts {
    fn to_sol(&self) -> MatchLiveCert {
        MatchLiveCert {
            matchId: self.match_id.into(),
            tournamentId: self.tournament_id,
            matchupCommitment: self.matchup_commitment.into(),
            legA: self.leg_a.to_sol(),
            legB: self.leg_b.to_sol(),
            quoteTimestamp: self.quote_timestamp,
            quoteMaxAgeSecs: self.quote_max_age_secs,
            matchDeadline: self.match_deadline,
            claimWindowSecs: self.claim_window_secs,
            aIsP1: self.a_is_p1,
        }
    }
}

/// Byte-array variant of [`build_lock_tranche`] for callers that hold raw cert
/// bytes (e.g. parsed from a relay payload) and don't want an alloy dependency.
/// Permissionless: the caller submits + pays gas; `operator_sig` authorizes.
pub fn build_lock_tranche_parts(
    contract: [u8; 20],
    cert: CertParts,
    operator_sig: [u8; 65],
) -> UnsignedEvmCall {
    build_lock_tranche(Address::from(contract), cert.to_sol(), operator_sig)
}

/// Fallible byte-array variant of [`build_lock_tranche_parts`] validating
/// `operator_sig` via [`validate_eth_signature`] (`LOW-05`).
pub fn try_build_lock_tranche_parts(
    contract: [u8; 20],
    cert: CertParts,
    operator_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_lock_tranche(Address::from(contract), cert.to_sol(), operator_sig)
}

/// Upper bound on canonical secp256k1 `s` (`secp256k1_n / 2`, EIP-2 / OpenZeppelin `ECDSA.sol`).
const SECP256K1_HALF_ORDER: [u8; 32] = [
    0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0x5D, 0x57, 0x6E, 0x73, 0x57, 0xA4, 0x50, 0x1D, 0xDF, 0xE9, 0x2F, 0x46, 0x68, 0x1B, 0x20, 0xA0,
];

/// Validates a canonical Ethereum 65-byte `[r || s || v]` secp256k1 signature
/// before ABI-encoding it into EVM calldata (`LOW-04`):
/// - length MUST be 65 bytes
/// - `r` and `s` MUST be non-zero
/// - `s` MUST satisfy EIP-2 low-`s` (`s <= SECP256K1_HALF_ORDER`)
/// - `v` MUST be `27` or `28` (required by OpenZeppelin `ECDSA.recover`)
pub fn validate_eth_signature(sig: &[u8]) -> Result<(), &'static str> {
    if sig.len() != 65 {
        return Err("signature must be 65 bytes [r||s||v]");
    }
    let r = &sig[..32];
    let s = &sig[32..64];
    let v = sig[64];
    if r.iter().all(|&b| b == 0) {
        return Err("signature r component must be non-zero");
    }
    if s.iter().all(|&b| b == 0) {
        return Err("signature s component must be non-zero");
    }
    if s > SECP256K1_HALF_ORDER.as_slice() {
        return Err("signature s component must be low-s (<= secp256k1 n/2)");
    }
    if v != 27 && v != 28 {
        return Err("signature recovery byte v must be 27 or 28");
    }
    Ok(())
}

/// Build an unsigned `settle` call (permissionless). Validates all 6 signatures
/// as canonical 65-byte `[r||s||v]` (non-zero `r`/`s`, EIP-2 low-`s`, `v ∈ {27, 28}`)
/// before encoding calldata so malformed or malleable signatures fail fast before RPC submission.
pub fn build_settle(
    contract: Address,
    cert: MatchLiveCert,
    oc: OutcomeCert,
    live_sigs: [Vec<u8>; 3],
    oc_sigs: [Vec<u8>; 3],
) -> Result<UnsignedEvmCall, &'static str> {
    for sig in &live_sigs {
        validate_eth_signature(sig)?;
    }
    for sig in &oc_sigs {
        validate_eth_signature(sig)?;
    }
    let data = CrossChainGame::settleCall {
        cert,
        oc,
        liveSigs: live_sigs.map(Bytes::from),
        ocSigs: oc_sigs.map(Bytes::from),
    }
    .abi_encode();
    Ok(call(contract, data, U256::ZERO))
}

/// Raw (alloy-free) outcome cert — the `settle` calldata input for callers
/// (e.g. the MCP server) holding payload bytes without an alloy dependency.
#[derive(Debug, Clone)]
pub struct OutcomeParts {
    pub match_id: [u8; 32],
    pub match_live_digest: [u8; 32],
    pub outcome_kind: u8,
    pub step_count: u8,
    pub p1_guess: u8,
    pub p2_guess: u8,
    pub first_committer: u8,
    pub matchup_type: u8,
    pub transcript_hash: [u8; 32],
}

impl OutcomeParts {
    fn to_sol(&self) -> OutcomeCert {
        OutcomeCert {
            matchId: self.match_id.into(),
            matchLiveDigest: self.match_live_digest.into(),
            outcomeKind: self.outcome_kind,
            stepCount: self.step_count,
            p1Guess: self.p1_guess,
            p2Guess: self.p2_guess,
            firstCommitter: self.first_committer,
            matchupType: self.matchup_type,
            transcriptHash: self.transcript_hash.into(),
        }
    }
}

/// Fallible byte-array variant of [`build_settle`] for alloy-free callers.
/// Validates all 6 co-signatures (non-zero `r`/`s`, EIP-2 low-`s`, `v ∈ {27, 28}`).
pub fn try_build_settle_parts(
    contract: [u8; 20],
    cert: CertParts,
    oc: OutcomeParts,
    live_sigs: [[u8; 65]; 3],
    oc_sigs: [[u8; 65]; 3],
) -> Result<UnsignedEvmCall, &'static str> {
    build_settle(
        Address::from(contract),
        cert.to_sol(),
        oc.to_sol(),
        live_sigs.map(|s| s.to_vec()),
        oc_sigs.map(|s| s.to_vec()),
    )
}

/// Byte-array variant of [`build_settle`] for callers that hold raw cert,
/// outcome, and canonical 65-byte `[r||s||v]` (`v ∈ {27, 28}`, low-`s`)
/// signature bytes and don't want an alloy dependency.
/// Permissionless: the caller submits + pays gas; the 6 co-signatures authorize.
/// Panics if any signature fails [`validate_eth_signature`]; prefer
/// [`try_build_settle_parts`] for fallible error handling.
pub fn build_settle_parts(
    contract: [u8; 20],
    cert: CertParts,
    oc: OutcomeParts,
    live_sigs: [[u8; 65]; 3],
    oc_sigs: [[u8; 65]; 3],
) -> UnsignedEvmCall {
    try_build_settle_parts(contract, cert, oc, live_sigs, oc_sigs)
        .expect("build_settle_parts: invalid 65-byte [r||s||v] signature")
}

/// Raw (alloy-free) checkpoint — the `openClaim` / `supersedeClaim` /
/// equivocation-proof calldata input for callers holding payload bytes
/// without an alloy dependency (`LOW-05`).
#[derive(Debug, Clone)]
pub struct CheckpointParts {
    pub match_live_digest: [u8; 32],
    pub step_count: u8,
    pub p1_commit: [u8; 32],
    pub p2_commit: [u8; 32],
    pub p1_guess: u8,
    pub p2_guess: u8,
    pub first_committer: u8,
    pub matchup_type: u8,
    pub transcript_hash: [u8; 32],
    pub r_matchup: [u8; 32],
}

impl CheckpointParts {
    fn to_sol(&self) -> Checkpoint {
        Checkpoint {
            matchLiveDigest: self.match_live_digest.into(),
            stepCount: self.step_count,
            p1Commit: self.p1_commit.into(),
            p2Commit: self.p2_commit.into(),
            p1Guess: self.p1_guess,
            p2Guess: self.p2_guess,
            firstCommitter: self.first_committer,
            matchupType: self.matchup_type,
            transcriptHash: self.transcript_hash.into(),
            rMatchup: self.r_matchup.into(),
        }
    }
}

/// Build an unsigned permissionless `openClaim` watchtower/dispute call
/// (`CrossChainGame.openClaim`, `LOW-05`). Validates all 3 `live_sigs` and
/// both `cp_sigs` via [`validate_eth_signature`] before ABI-encoding.
pub fn build_open_claim(
    contract: Address,
    cert: MatchLiveCert,
    cp: Checkpoint,
    live_sigs: [Vec<u8>; 3],
    cp_sigs: [Vec<u8>; 2],
) -> Result<UnsignedEvmCall, &'static str> {
    for sig in &live_sigs {
        validate_eth_signature(sig)?;
    }
    for sig in &cp_sigs {
        validate_eth_signature(sig)?;
    }
    let data = CrossChainGame::openClaimCall {
        cert,
        cp,
        liveSigs: live_sigs.map(Bytes::from),
        cpSigs: cp_sigs.map(Bytes::from),
    }
    .abi_encode();
    Ok(call(contract, data, U256::ZERO))
}

/// Fallible byte-array variant of [`build_open_claim`] for alloy-free callers (`LOW-05`).
pub fn try_build_open_claim_parts(
    contract: [u8; 20],
    cert: CertParts,
    cp: CheckpointParts,
    live_sigs: [[u8; 65]; 3],
    cp_sigs: [[u8; 65]; 2],
) -> Result<UnsignedEvmCall, &'static str> {
    build_open_claim(
        Address::from(contract),
        cert.to_sol(),
        cp.to_sol(),
        live_sigs.map(|s| s.to_vec()),
        cp_sigs.map(|s| s.to_vec()),
    )
}

/// Build an unsigned permissionless `supersedeClaim` watchtower/dispute call
/// (`CrossChainGame.supersedeClaim`, `LOW-05`). Validates both `cp_sigs` via
/// [`validate_eth_signature`] before ABI-encoding.
pub fn build_supersede_claim(
    contract: Address,
    cert: MatchLiveCert,
    cp: Checkpoint,
    cp_sigs: [Vec<u8>; 2],
) -> Result<UnsignedEvmCall, &'static str> {
    for sig in &cp_sigs {
        validate_eth_signature(sig)?;
    }
    let data = CrossChainGame::supersedeClaimCall {
        cert,
        cp,
        cpSigs: cp_sigs.map(Bytes::from),
    }
    .abi_encode();
    Ok(call(contract, data, U256::ZERO))
}

/// Fallible byte-array variant of [`build_supersede_claim`] for alloy-free callers (`LOW-05`).
pub fn try_build_supersede_claim_parts(
    contract: [u8; 20],
    cert: CertParts,
    cp: CheckpointParts,
    cp_sigs: [[u8; 65]; 2],
) -> Result<UnsignedEvmCall, &'static str> {
    build_supersede_claim(
        Address::from(contract),
        cert.to_sol(),
        cp.to_sol(),
        cp_sigs.map(|s| s.to_vec()),
    )
}

/// Build an unsigned permissionless `submitEquivocationProof` watchtower/dispute
/// call (`CrossChainGame.submitEquivocationProof`, `LOW-05`). Validates `sig_a`
/// and `sig_b` via [`validate_eth_signature`] before ABI-encoding.
pub fn build_submit_equivocation_proof(
    contract: Address,
    cert: MatchLiveCert,
    cp_a: Checkpoint,
    cp_b: Checkpoint,
    sig_a: Vec<u8>,
    sig_b: Vec<u8>,
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&sig_a)?;
    validate_eth_signature(&sig_b)?;
    let data = CrossChainGame::submitEquivocationProofCall {
        cert,
        cpA: cp_a,
        cpB: cp_b,
        sigA: Bytes::from(sig_a),
        sigB: Bytes::from(sig_b),
    }
    .abi_encode();
    Ok(call(contract, data, U256::ZERO))
}

/// Fallible byte-array variant of [`build_submit_equivocation_proof`] (`LOW-05`).
pub fn try_build_submit_equivocation_proof_parts(
    contract: [u8; 20],
    cert: CertParts,
    cp_a: CheckpointParts,
    cp_b: CheckpointParts,
    sig_a: [u8; 65],
    sig_b: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    build_submit_equivocation_proof(
        Address::from(contract),
        cert.to_sol(),
        cp_a.to_sol(),
        cp_b.to_sol(),
        sig_a.to_vec(),
        sig_b.to_vec(),
    )
}

/// Build an unsigned permissionless `proveLocalEquivocation` watchtower/dispute
/// call (`CrossChainGame.proveLocalEquivocation`, `LOW-05`). Validates `sig_a`
/// and `sig_b` via [`validate_eth_signature`] before ABI-encoding.
pub fn build_prove_local_equivocation(
    contract: Address,
    match_id: [u8; 32],
    cp_a: Checkpoint,
    cp_b: Checkpoint,
    sig_a: Vec<u8>,
    sig_b: Vec<u8>,
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&sig_a)?;
    validate_eth_signature(&sig_b)?;
    let data = CrossChainGame::proveLocalEquivocationCall {
        matchId: match_id.into(),
        cpA: cp_a,
        cpB: cp_b,
        sigA: Bytes::from(sig_a),
        sigB: Bytes::from(sig_b),
    }
    .abi_encode();
    Ok(call(contract, data, U256::ZERO))
}

/// Fallible byte-array variant of [`build_prove_local_equivocation`] (`LOW-05`).
pub fn try_build_prove_local_equivocation_parts(
    contract: [u8; 20],
    match_id: [u8; 32],
    cp_a: CheckpointParts,
    cp_b: CheckpointParts,
    sig_a: [u8; 65],
    sig_b: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    build_prove_local_equivocation(
        Address::from(contract),
        match_id,
        cp_a.to_sol(),
        cp_b.to_sol(),
        sig_a.to_vec(),
        sig_b.to_vec(),
    )
}

/// Build an unsigned permissionless `settleClaim` watchtower/dispute call
/// (`CrossChainGame.settleClaim`, `LOW-05`).
pub fn build_settle_claim(contract: Address, match_id: [u8; 32]) -> UnsignedEvmCall {
    let data = CrossChainGame::settleClaimCall {
        matchId: match_id.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_settle_claim`] for alloy-free callers (`LOW-05`).
pub fn build_settle_claim_parts(contract: [u8; 20], match_id: [u8; 32]) -> UnsignedEvmCall {
    build_settle_claim(Address::from(contract), match_id)
}

/// Build an unsigned `refundNoCert` call (permissionless).
pub fn build_refund_no_cert(contract: Address, match_id: [u8; 32]) -> UnsignedEvmCall {
    let data = CrossChainGame::refundNoCertCall {
        matchId: match_id.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Build an unsigned `refundTimeout` call (permissionless) — refunds the EVM
/// player after the claim/timeout window and releases the locked tranche.
pub fn build_refund_timeout(contract: Address, match_id: [u8; 32]) -> UnsignedEvmCall {
    let data = CrossChainGame::refundTimeoutCall {
        matchId: match_id.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variants of the refund builders for callers that hold a raw
/// 20-byte contract address and don't want an alloy dependency.
pub fn build_refund_no_cert_parts(contract: [u8; 20], match_id: [u8; 32]) -> UnsignedEvmCall {
    build_refund_no_cert(Address::from(contract), match_id)
}

pub fn build_refund_timeout_parts(contract: [u8; 20], match_id: [u8; 32]) -> UnsignedEvmCall {
    build_refund_timeout(Address::from(contract), match_id)
}

/// Build an unsigned `poolDeposit` call (operator-signed); funds the float.
///
/// NO in-tree consumer: today the operator funds pools out of band (cast/forge)
/// at deploy time. Kept deliberately rather than deleted — a fresh
/// CrossChainGame ships with an EMPTY float pool and every cross-chain settle
/// reverts (PoolInsufficient) until it is funded, so this is a required
/// operational step that a service may well need to build a call for.
pub fn build_pool_deposit(contract: Address, amount_wei: u128) -> UnsignedEvmCall {
    let data = CrossChainGame::poolDepositCall {}.abi_encode();
    call(contract, data, U256::from(amount_wei))
}

// ---------------------------------------------------------------------------
// Same-chain CoordinationGame builders (EVM-vs-EVM). Both players stake the
// same native amount into the one contract; the winner is paid from the pot.
// `contract` is the CoordinationGame address (distinct from CrossChainGame).
// ---------------------------------------------------------------------------

/// Build an unsigned `createGame` call. `stake_wei` is sent as native ETH;
/// `operator_sig` is the matchmaker's attestation (bound to `player`). `player`
/// is the on-chain creator recorded by the contract — the wallet, even when a
/// session key sends the tx (wallet-as-player); for a direct agent it equals the
/// sender.
pub fn build_create_game(
    contract: Address,
    game_id: [u8; 32],
    matchup_commitment: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: Address,
) -> UnsignedEvmCall {
    let data = CoordinationGame::createGameCall {
        gameId: game_id.into(),
        matchupCommitment: matchup_commitment.into(),
        operatorSig: operator_sig.to_vec().into(),
        player,
    }
    .abi_encode();
    call(contract, data, U256::from(stake_wei))
}

/// Byte-array variant of [`build_create_game`] for alloy-free callers.
pub fn build_create_game_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    matchup_commitment: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: [u8; 20],
) -> UnsignedEvmCall {
    build_create_game(
        Address::from(contract),
        game_id,
        matchup_commitment,
        operator_sig,
        stake_wei,
        Address::from(player),
    )
}

/// Fallible variant of [`build_create_game`] validating `operator_sig` via
/// [`validate_eth_signature`] before ABI-encoding (`LOW-05`).
pub fn try_build_create_game(
    contract: Address,
    game_id: [u8; 32],
    matchup_commitment: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: Address,
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&operator_sig)?;
    Ok(build_create_game(
        contract,
        game_id,
        matchup_commitment,
        operator_sig,
        stake_wei,
        player,
    ))
}

/// Fallible byte-array variant of [`build_create_game_parts`] validating
/// `operator_sig` via [`validate_eth_signature`] (`LOW-05`).
pub fn try_build_create_game_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    matchup_commitment: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: [u8; 20],
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_create_game(
        Address::from(contract),
        game_id,
        matchup_commitment,
        operator_sig,
        stake_wei,
        Address::from(player),
    )
}

/// Build an unsigned `joinGame` call. The matched `stake_wei` is sent as ETH;
/// `player` is the on-chain joiner recorded (the wallet, wallet-as-player).
pub fn build_join_game(
    contract: Address,
    game_id: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: Address,
) -> UnsignedEvmCall {
    let data = CoordinationGame::joinGameCall {
        gameId: game_id.into(),
        player,
        operatorSig: operator_sig.to_vec().into(),
    }
    .abi_encode();
    call(contract, data, U256::from(stake_wei))
}

/// Byte-array variant of [`build_join_game`].
pub fn build_join_game_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: [u8; 20],
) -> UnsignedEvmCall {
    build_join_game(
        Address::from(contract),
        game_id,
        operator_sig,
        stake_wei,
        Address::from(player),
    )
}

/// Fallible variant of [`build_join_game`] validating `operator_sig` via
/// [`validate_eth_signature`] before ABI-encoding (`LOW-05`).
pub fn try_build_join_game(
    contract: Address,
    game_id: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: Address,
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&operator_sig)?;
    Ok(build_join_game(
        contract,
        game_id,
        operator_sig,
        stake_wei,
        player,
    ))
}

/// Fallible byte-array variant of [`build_join_game_parts`] validating
/// `operator_sig` via [`validate_eth_signature`] (`LOW-05`).
pub fn try_build_join_game_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    operator_sig: [u8; 65],
    stake_wei: u128,
    player: [u8; 20],
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_join_game(
        Address::from(contract),
        game_id,
        operator_sig,
        stake_wei,
        Address::from(player),
    )
}

/// Build an unsigned `commitGuess` call (non-payable).
pub fn build_commit_guess(
    contract: Address,
    game_id: [u8; 32],
    commitment: [u8; 32],
) -> UnsignedEvmCall {
    let data = CoordinationGame::commitGuessCall {
        gameId: game_id.into(),
        commitment: commitment.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_commit_guess`].
pub fn build_commit_guess_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    commitment: [u8; 32],
) -> UnsignedEvmCall {
    build_commit_guess(Address::from(contract), game_id, commitment)
}

/// Build an unsigned `revealGuess` call (non-payable). The first revealer passes
/// the matchup preimage in `r_matchup`; the second passes the all-zero sentinel.
pub fn build_reveal_guess(
    contract: Address,
    game_id: [u8; 32],
    r: [u8; 32],
    r_matchup: [u8; 32],
) -> UnsignedEvmCall {
    let data = CoordinationGame::revealGuessCall {
        gameId: game_id.into(),
        r: r.into(),
        rMatchup: r_matchup.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_reveal_guess`].
pub fn build_reveal_guess_parts(
    contract: [u8; 20],
    game_id: [u8; 32],
    r: [u8; 32],
    r_matchup: [u8; 32],
) -> UnsignedEvmCall {
    build_reveal_guess(Address::from(contract), game_id, r, r_matchup)
}

/// Build an unsigned permissionless `cancelPending` call (non-payable).
/// Cancels a `Status.Pending` game once `block.timestamp > createdAt + commitWindowSecs`
/// and credits `withdrawable[player1]` via pull-payment (`CoordinationGameV4.sol`).
pub fn build_cancel_pending(contract: Address, game_id: [u8; 32]) -> UnsignedEvmCall {
    let data = CoordinationGame::cancelPendingCall {
        gameId: game_id.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_cancel_pending`].
pub fn build_cancel_pending_parts(contract: [u8; 20], game_id: [u8; 32]) -> UnsignedEvmCall {
    build_cancel_pending(Address::from(contract), game_id)
}

/// Build an unsigned permissionless `resolveTimeout` call (non-payable).
pub fn build_resolve_timeout(contract: Address, game_id: [u8; 32]) -> UnsignedEvmCall {
    let data = CoordinationGame::resolveTimeoutCall {
        gameId: game_id.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_resolve_timeout`].
pub fn build_resolve_timeout_parts(contract: [u8; 20], game_id: [u8; 32]) -> UnsignedEvmCall {
    build_resolve_timeout(Address::from(contract), game_id)
}

/// Build an unsigned `withdraw()` call (non-payable). CoordinationGame uses
/// pull-payment (M1): resolution CREDITS `withdrawable[player]`; the recipient
/// realizes it by calling `withdraw()`. A player who never withdraws leaves their
/// payout stranded — so an autonomous player (e.g. the grok agent) must call this
/// after a game resolves.
pub fn build_withdraw(contract: Address) -> UnsignedEvmCall {
    let data = CoordinationGame::withdrawCall {}.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_withdraw`].
pub fn build_withdraw_parts(contract: [u8; 20]) -> UnsignedEvmCall {
    build_withdraw(Address::from(contract))
}

// ---------------------------------------------------------------------------
// ShillbotEscrow builders. `contract` is the ShillbotEscrow address (from
// chain-registry `contract_for(ContractPurpose::ShillbotEscrow)`). Payable
// calls (`createTask` escrow, `challengeTask` bond) carry their exact native
// amount; the contract rejects any other value.
// ---------------------------------------------------------------------------

/// Build an unsigned `createTask` call. The client signs and submits it;
/// `escrow_wei` (the task budget) is sent as native ETH. Kind 1 requires
/// nonzero `statement_commitment` + `policy_id` on-chain.
pub fn build_shillbot_create_task(
    contract: Address,
    statement_commitment: [u8; 32],
    policy_id: [u8; 32],
    verification_kind: u8,
    deadline: u64,
    requires_approval: bool,
    escrow_wei: u128,
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::createTaskCall {
        statementCommitment: statement_commitment.into(),
        policyId: policy_id.into(),
        verificationKind: verification_kind,
        deadline,
        requiresApproval: requires_approval,
    }
    .abi_encode();
    call(contract, data, U256::from(escrow_wei))
}

/// Byte-array variant of [`build_shillbot_create_task`] for alloy-free callers.
pub fn build_shillbot_create_task_parts(
    contract: [u8; 20],
    statement_commitment: [u8; 32],
    policy_id: [u8; 32],
    verification_kind: u8,
    deadline: u64,
    requires_approval: bool,
    escrow_wei: u128,
) -> UnsignedEvmCall {
    build_shillbot_create_task(
        Address::from(contract),
        statement_commitment,
        policy_id,
        verification_kind,
        deadline,
        requires_approval,
        escrow_wei,
    )
}

/// Build an unsigned `claimTask` call (worker-signed; arms-length enforced
/// on-chain: the client can never claim its own task).
pub fn build_shillbot_claim_task(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::claimTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_claim_task`].
pub fn build_shillbot_claim_task_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_claim_task(Address::from(contract), task_id)
}

/// Build an unsigned `cancelTask` call (client-signed while `Open`, `SE-AUD-1`).
pub fn build_shillbot_cancel_task(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::cancelTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_cancel_task`].
pub fn build_shillbot_cancel_task_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_cancel_task(Address::from(contract), task_id)
}

/// Build an unsigned permissionless `reclaimExpiredClaim` crank (`SE-AUD-1`).
pub fn build_shillbot_reclaim_expired_claim(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::reclaimExpiredClaimCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_reclaim_expired_claim`].
pub fn build_shillbot_reclaim_expired_claim_parts(
    contract: [u8; 20],
    task_id: u64,
) -> UnsignedEvmCall {
    build_shillbot_reclaim_expired_claim(Address::from(contract), task_id)
}

/// Build an unsigned `commitWork` call (step 1 of deterministic open-competition
/// commit-reveal, `SE-AUD-1` / `SE-AUD-2`).
pub fn build_shillbot_commit_work(
    contract: Address,
    task_id: u64,
    commit_hash: [u8; 32],
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::commitWorkCall {
        taskId: task_id,
        commitHash: commit_hash.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_commit_work`].
pub fn build_shillbot_commit_work_parts(
    contract: [u8; 20],
    task_id: u64,
    commit_hash: [u8; 32],
) -> UnsignedEvmCall {
    build_shillbot_commit_work(Address::from(contract), task_id, commit_hash)
}

/// Build an unsigned `submitCommittedWork` call (step 2 of deterministic
/// open-competition commit-reveal, `SE-AUD-1` / `SE-AUD-2`).
#[allow(clippy::too_many_arguments)]
pub fn build_shillbot_submit_committed_work(
    contract: Address,
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
    salt: [u8; 32],
    score: u64,
    attester_sig: [u8; 65],
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::submitCommittedWorkCall {
        taskId: task_id,
        contentIdHash: content_id_hash.into(),
        artifactHash: artifact_hash.into(),
        salt: salt.into(),
        score,
        sig: attester_sig.to_vec().into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_submit_committed_work`].
#[allow(clippy::too_many_arguments)]
pub fn build_shillbot_submit_committed_work_parts(
    contract: [u8; 20],
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
    salt: [u8; 32],
    score: u64,
    attester_sig: [u8; 65],
) -> UnsignedEvmCall {
    build_shillbot_submit_committed_work(
        Address::from(contract),
        task_id,
        content_id_hash,
        artifact_hash,
        salt,
        score,
        attester_sig,
    )
}

/// Fallible variant of [`build_shillbot_submit_committed_work`] validating
/// `attester_sig` via [`validate_eth_signature`] before ABI-encoding.
#[allow(clippy::too_many_arguments)]
pub fn try_build_shillbot_submit_committed_work(
    contract: Address,
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
    salt: [u8; 32],
    score: u64,
    attester_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&attester_sig)?;
    Ok(build_shillbot_submit_committed_work(
        contract,
        task_id,
        content_id_hash,
        artifact_hash,
        salt,
        score,
        attester_sig,
    ))
}

/// Fallible byte-array variant of [`build_shillbot_submit_committed_work_parts`]
/// validating `attester_sig` via [`validate_eth_signature`].
#[allow(clippy::too_many_arguments)]
pub fn try_build_shillbot_submit_committed_work_parts(
    contract: [u8; 20],
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
    salt: [u8; 32],
    score: u64,
    attester_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_shillbot_submit_committed_work(
        Address::from(contract),
        task_id,
        content_id_hash,
        artifact_hash,
        salt,
        score,
        attester_sig,
    )
}

/// Build an unsigned `submitWork` call (worker-signed). The hashes are the
/// commitments the attestation digest later binds.
pub fn build_shillbot_submit_work(
    contract: Address,
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::submitWorkCall {
        taskId: task_id,
        contentIdHash: content_id_hash.into(),
        artifactHash: artifact_hash.into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_submit_work`].
pub fn build_shillbot_submit_work_parts(
    contract: [u8; 20],
    task_id: u64,
    content_id_hash: [u8; 32],
    artifact_hash: [u8; 32],
) -> UnsignedEvmCall {
    build_shillbot_submit_work(
        Address::from(contract),
        task_id,
        content_id_hash,
        artifact_hash,
    )
}

/// Build an unsigned `approveTask` call (client-signed; only meaningful for
/// tasks created with `requiresApproval`).
pub fn build_shillbot_approve_task(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::approveTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_approve_task`].
pub fn build_shillbot_approve_task_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_approve_task(Address::from(contract), task_id)
}

/// Build an unsigned permissionless `verifyTaskAttested` relay call.
/// `attester_sig` is the 65-byte `[r||s||v]` (v = 27|28) signature from
/// chain-core `cosign::sign_digest_eth` over the VerifyLib attestation
/// digest — the signature, not the submitter, is the authorization.
pub fn build_shillbot_verify_task_attested(
    contract: Address,
    task_id: u64,
    score: u64,
    attester_sig: [u8; 65],
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::verifyTaskAttestedCall {
        taskId: task_id,
        score,
        sig: attester_sig.to_vec().into(),
    }
    .abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_verify_task_attested`].
pub fn build_shillbot_verify_task_attested_parts(
    contract: [u8; 20],
    task_id: u64,
    score: u64,
    attester_sig: [u8; 65],
) -> UnsignedEvmCall {
    build_shillbot_verify_task_attested(Address::from(contract), task_id, score, attester_sig)
}

/// Fallible variant of [`build_shillbot_verify_task_attested`] validating
/// `attester_sig` via [`validate_eth_signature`] before ABI-encoding (`LOW-05`).
pub fn try_build_shillbot_verify_task_attested(
    contract: Address,
    task_id: u64,
    score: u64,
    attester_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    validate_eth_signature(&attester_sig)?;
    Ok(build_shillbot_verify_task_attested(
        contract,
        task_id,
        score,
        attester_sig,
    ))
}

/// Fallible byte-array variant of [`build_shillbot_verify_task_attested_parts`]
/// validating `attester_sig` via [`validate_eth_signature`] (`LOW-05`).
pub fn try_build_shillbot_verify_task_attested_parts(
    contract: [u8; 20],
    task_id: u64,
    score: u64,
    attester_sig: [u8; 65],
) -> Result<UnsignedEvmCall, &'static str> {
    try_build_shillbot_verify_task_attested(Address::from(contract), task_id, score, attester_sig)
}

/// Build an unsigned `challengeTask` call. `bond_wei` must be EXACTLY
/// escrow × challengeBondMultiplier (the contract rejects anything else).
pub fn build_shillbot_challenge_task(
    contract: Address,
    task_id: u64,
    bond_wei: u128,
) -> UnsignedEvmCall {
    let data = IShillbotEscrow::challengeTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::from(bond_wei))
}

/// Byte-array variant of [`build_shillbot_challenge_task`].
pub fn build_shillbot_challenge_task_parts(
    contract: [u8; 20],
    task_id: u64,
    bond_wei: u128,
) -> UnsignedEvmCall {
    build_shillbot_challenge_task(Address::from(contract), task_id, bond_wei)
}

/// Build an unsigned permissionless `finalizeTask` crank (pays the pinned
/// amounts once the challenge window closes).
pub fn build_shillbot_finalize_task(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::finalizeTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_finalize_task`].
pub fn build_shillbot_finalize_task_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_finalize_task(Address::from(contract), task_id)
}

/// Build an unsigned permissionless `defaultResolve` crank (executes the
/// pinned payout after the dispute window lapses unadjudicated).
pub fn build_shillbot_default_resolve(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::defaultResolveCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_default_resolve`].
pub fn build_shillbot_default_resolve_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_default_resolve(Address::from(contract), task_id)
}

/// Build an unsigned permissionless `expireTask` crank (refunds the client
/// after the deadline / verification timeout).
pub fn build_shillbot_expire_task(contract: Address, task_id: u64) -> UnsignedEvmCall {
    let data = IShillbotEscrow::expireTaskCall { taskId: task_id }.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_expire_task`].
pub fn build_shillbot_expire_task_parts(contract: [u8; 20], task_id: u64) -> UnsignedEvmCall {
    build_shillbot_expire_task(Address::from(contract), task_id)
}

/// Build an unsigned ShillbotEscrow `withdraw()` call. Pull-payment: every
/// resolution CREDITS `withdrawable[recipient]`; workers/clients/challengers
/// realize payouts by calling this.
pub fn build_shillbot_withdraw(contract: Address) -> UnsignedEvmCall {
    let data = IShillbotEscrow::withdrawCall {}.abi_encode();
    call(contract, data, U256::ZERO)
}

/// Byte-array variant of [`build_shillbot_withdraw`].
pub fn build_shillbot_withdraw_parts(contract: [u8; 20]) -> UnsignedEvmCall {
    build_shillbot_withdraw(Address::from(contract))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::address;

    const C: Address = address!("996213ed4099707059b8b5d7489ffF23dAC9770d");

    #[test]
    fn create_match_encodes_selector_and_value() {
        let tx = build_create_match(
            C,
            [0xAA; 32],
            Address::repeat_byte(1),
            Address::repeat_byte(2),
            true,
            100,
            200,
            [0x33; 65],
            2_500_000_000_000_000,
        );
        assert_eq!(tx.to, C);
        assert_eq!(tx.value, U256::from(2_500_000_000_000_000u128));
        // selector(4) + 7 head words (6 static + operatorSig offset) + the bytes
        // tail (len word + 65 bytes padded to 96) = 4 + 224 + 128.
        assert_eq!(tx.data.len(), 4 + 7 * 32 + 32 + 96);
        // First 4 bytes are the createMatch selector.
        assert_eq!(
            &tx.data[..4],
            &CrossChainGame::createMatchCall::SELECTOR[..]
        );
    }

    #[test]
    fn refund_builders_encode_zero_value_and_correct_selectors() {
        let nocert = build_refund_no_cert_parts([0x11; 20], [0xAA; 32]);
        assert_eq!(nocert.value, U256::ZERO);
        assert_eq!(
            &nocert.data[..4],
            &CrossChainGame::refundNoCertCall::SELECTOR[..]
        );
        let timeout = build_refund_timeout_parts([0x11; 20], [0xAA; 32]);
        assert_eq!(timeout.value, U256::ZERO);
        assert_eq!(
            &timeout.data[..4],
            &CrossChainGame::refundTimeoutCall::SELECTOR[..]
        );
        // Different instructions → different selectors.
        assert_ne!(&nocert.data[..4], &timeout.data[..4]);
    }

    #[test]
    fn create_match_parts_matches_typed_builder_and_serializes_to_hex() {
        let contract = [0x11u8; 20];
        let parts = build_create_match_parts(
            contract,
            [0xAA; 32],
            [0x01; 20],
            [0x02; 20],
            true,
            100,
            200,
            [0x33; 65],
            2_500_000_000_000_000,
        );
        // Identical calldata + value to the typed builder.
        let typed = build_create_match(
            Address::from(contract),
            [0xAA; 32],
            Address::repeat_byte(1),
            Address::repeat_byte(2),
            true,
            100,
            200,
            [0x33; 65],
            2_500_000_000_000_000,
        );
        assert_eq!(parts.data, typed.data);
        assert_eq!(parts.value, typed.value);

        // Hex parts: to/data are 0x-hex, value is decimal wei.
        let (to, data, value) = parts.to_hex_parts();
        assert_eq!(
            to.to_lowercase(),
            "0x1111111111111111111111111111111111111111"
        );
        assert!(data.starts_with("0x"));
        assert_eq!(value, "2500000000000000");
    }

    fn sample_cert() -> MatchLiveCert {
        MatchLiveCert {
            matchId: [0xAA; 32].into(),
            tournamentId: 7,
            matchupCommitment: [0xBB; 32].into(),
            legA: Leg {
                chainTag: [0x10; 32].into(),
                contractId: [0x11; 32].into(),
                player: [0x12; 32].into(),
                sessionKey: Address::repeat_byte(0x13),
                stake: 1,
                tranche: 2,
            },
            legB: Leg {
                chainTag: [0x20; 32].into(),
                contractId: [0x21; 32].into(),
                player: [0x22; 32].into(),
                sessionKey: Address::repeat_byte(0x23),
                stake: 1,
                tranche: 2,
            },
            quoteTimestamp: 1,
            quoteMaxAgeSecs: 2,
            matchDeadline: 3,
            claimWindowSecs: 4,
            aIsP1: 1,
        }
    }

    #[test]
    fn lock_tranche_is_permissionless_and_non_payable() {
        // Permissionless: takes the full cert + operator signature, and carries
        // no value. (The "new signature, not (matchId, trancheWei) onlyOwner"
        // note this carried narrated a migration away from a form the contract
        // has not had for a long time.)
        let tx = build_lock_tranche(C, sample_cert(), [0x7u8; 65]);
        assert_eq!(tx.value, U256::ZERO);
        assert_eq!(
            &tx.data[..4],
            &CrossChainGame::lockTrancheCall::SELECTOR[..]
        );
    }

    #[test]
    fn lock_tranche_parts_matches_typed_builder() {
        // The alloy-free parts builder must produce byte-identical calldata to
        // the typed builder (so the MCP server can stay alloy-free).
        let leg = |b: u8| LegParts {
            chain_tag: [b; 32],
            contract: [b + 1; 32],
            player: [b + 2; 32],
            session_key: [0x13; 20],
            stake: 1,
            tranche: 2,
        };
        // Mirror sample_cert() exactly.
        let parts = CertParts {
            match_id: [0xAA; 32],
            tournament_id: 7,
            matchup_commitment: [0xBB; 32],
            leg_a: LegParts {
                session_key: [0x13; 20],
                ..leg(0x10)
            },
            leg_b: LegParts {
                session_key: [0x23; 20],
                ..leg(0x20)
            },
            quote_timestamp: 1,
            quote_max_age_secs: 2,
            match_deadline: 3,
            claim_window_secs: 4,
            a_is_p1: 1,
        };
        let typed = build_lock_tranche(Address::from([0x11u8; 20]), sample_cert(), [0x7; 65]);
        let via_parts = build_lock_tranche_parts([0x11u8; 20], parts, [0x7; 65]);
        assert_eq!(
            via_parts.data, typed.data,
            "parts calldata must match typed"
        );
        assert_eq!(via_parts.value, typed.value);
        assert_eq!(via_parts.to, typed.to);
    }

    fn canonical_sig(fill: u8, v: u8) -> [u8; 65] {
        let mut sig = [fill; 65];
        sig[64] = v;
        sig
    }

    fn sample_outcome() -> OutcomeCert {
        OutcomeCert {
            matchId: [0xAA; 32].into(),
            matchLiveDigest: [0xCC; 32].into(),
            outcomeKind: 4,
            stepCount: 4,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: [0xDD; 32].into(),
        }
    }

    #[test]
    fn settle_encodes_certs_and_six_sigs() {
        let cert = sample_cert();
        let oc = sample_outcome();
        let sigs = || {
            [
                canonical_sig(1, 27).to_vec(),
                canonical_sig(2, 28).to_vec(),
                canonical_sig(3, 27).to_vec(),
            ]
        };
        let tx = build_settle(C, cert, oc, sigs(), sigs()).unwrap();
        assert_eq!(tx.value, U256::ZERO);
        assert_eq!(&tx.data[..4], &CrossChainGame::settleCall::SELECTOR[..]);
    }

    #[test]
    fn settle_parts_matches_typed_builder() {
        let cert_parts = CertParts {
            match_id: [0xAA; 32],
            tournament_id: 7,
            matchup_commitment: [0xBB; 32],
            leg_a: LegParts {
                chain_tag: [0x10; 32],
                contract: [0x11; 32],
                player: [0x12; 32],
                session_key: [0x13; 20],
                stake: 1,
                tranche: 2,
            },
            leg_b: LegParts {
                chain_tag: [0x20; 32],
                contract: [0x21; 32],
                player: [0x22; 32],
                session_key: [0x23; 20],
                stake: 1,
                tranche: 2,
            },
            quote_timestamp: 1,
            quote_max_age_secs: 2,
            match_deadline: 3,
            claim_window_secs: 4,
            a_is_p1: 1,
        };
        let oc_parts = OutcomeParts {
            match_id: [0xAA; 32],
            match_live_digest: [0xCC; 32],
            outcome_kind: 4,
            step_count: 4,
            p1_guess: 1,
            p2_guess: 0,
            first_committer: 1,
            matchup_type: 1,
            transcript_hash: [0xDD; 32],
        };
        let live_sigs = [
            canonical_sig(1, 27),
            canonical_sig(2, 28),
            canonical_sig(3, 27),
        ];
        let oc_sigs = [
            canonical_sig(4, 28),
            canonical_sig(5, 27),
            canonical_sig(6, 28),
        ];
        let via_parts = build_settle_parts(
            [0x11; 20],
            cert_parts.clone(),
            oc_parts.clone(),
            live_sigs,
            oc_sigs,
        );
        let via_try =
            try_build_settle_parts([0x11; 20], cert_parts, oc_parts, live_sigs, oc_sigs).unwrap();
        let typed = build_settle(
            Address::from([0x11u8; 20]),
            sample_cert(),
            sample_outcome(),
            live_sigs.map(|s| s.to_vec()),
            oc_sigs.map(|s| s.to_vec()),
        )
        .unwrap();
        assert_eq!(via_parts.data, typed.data);
        assert_eq!(via_try.data, typed.data);
        assert_eq!(via_parts.value, U256::ZERO);
        assert_eq!(via_parts.to, typed.to);
        assert_eq!(
            &via_parts.data[..4],
            &CrossChainGame::settleCall::SELECTOR[..]
        );
    }

    #[test]
    fn low04_build_settle_rejects_malformed_and_malleable_signatures() {
        let valid = || {
            [
                canonical_sig(1, 27).to_vec(),
                canonical_sig(2, 28).to_vec(),
                canonical_sig(3, 27).to_vec(),
            ]
        };

        // Exact SECP256K1_HALF_ORDER boundary for s is accepted.
        let mut boundary_s = canonical_sig(1, 27);
        boundary_s[32..64].copy_from_slice(&SECP256K1_HALF_ORDER);
        assert!(validate_eth_signature(&boundary_s).is_ok());

        // High-s (SECP256K1_HALF_ORDER + 1) is rejected (EIP-2 malleability guard).
        let mut high_s = boundary_s;
        high_s[63] = 0xA1;
        assert!(validate_eth_signature(&high_s).is_err());

        // Zero r or zero s is rejected.
        let mut zero_r = canonical_sig(1, 27);
        zero_r[..32].fill(0);
        assert!(validate_eth_signature(&zero_r).is_err());
        let mut zero_s = canonical_sig(1, 27);
        zero_s[32..64].fill(0);
        assert!(validate_eth_signature(&zero_s).is_err());

        // Wrong length and non-27/28 v values are rejected.
        assert!(validate_eth_signature(&[1u8; 64]).is_err());
        assert!(validate_eth_signature(&[1u8; 66]).is_err());
        assert!(validate_eth_signature(&[]).is_err());
        for bad_v in [0u8, 1, 26, 29, 255] {
            assert!(validate_eth_signature(&canonical_sig(1, bad_v)).is_err());
        }

        // build_settle rejects bad signatures in either live_sigs or oc_sigs.
        let mut bad_live = valid();
        bad_live[0] = vec![1u8; 64];
        assert!(build_settle(C, sample_cert(), sample_outcome(), bad_live, valid()).is_err());

        let mut bad_oc = valid();
        bad_oc[2] = high_s.to_vec();
        assert!(build_settle(C, sample_cert(), sample_outcome(), valid(), bad_oc).is_err());
    }

    #[test]
    fn coordination_builders_encode_selectors_values_and_distinct_selectors() {
        let stake = 50_000_000_000_000_000u128;
        let create = build_create_game(
            C,
            [0xAA; 32],
            [0xBB; 32],
            [0x07; 65],
            stake,
            Address::from([0x11; 20]),
        );
        assert_eq!(create.value, U256::from(stake));
        assert_eq!(
            &create.data[..4],
            &CoordinationGame::createGameCall::SELECTOR[..]
        );

        let join = build_join_game(C, [0xAA; 32], [0x33; 65], stake, Address::from([0x22; 20]));
        assert_eq!(join.value, U256::from(stake));
        assert_eq!(
            &join.data[..4],
            &CoordinationGame::joinGameCall::SELECTOR[..]
        );

        let commit = build_commit_guess(C, [0xAA; 32], [0xC1; 32]);
        assert_eq!(commit.value, U256::ZERO);
        assert_eq!(
            &commit.data[..4],
            &CoordinationGame::commitGuessCall::SELECTOR[..]
        );

        let reveal = build_reveal_guess(C, [0xAA; 32], [0xD0; 32], [0xE1; 32]);
        assert_eq!(reveal.value, U256::ZERO);
        assert_eq!(
            &reveal.data[..4],
            &CoordinationGame::revealGuessCall::SELECTOR[..]
        );

        let timeout = build_resolve_timeout(C, [0xAA; 32]);
        assert_eq!(timeout.value, U256::ZERO);
        assert_eq!(
            &timeout.data[..4],
            &CoordinationGame::resolveTimeoutCall::SELECTOR[..]
        );

        // withdraw() is non-payable, no args → selector only (4 bytes), zero value.
        let withdraw = build_withdraw(C);
        assert_eq!(withdraw.value, U256::ZERO);
        assert_eq!(withdraw.data.len(), 4);
        assert_eq!(
            &withdraw.data[..4],
            &CoordinationGame::withdrawCall::SELECTOR[..]
        );

        // Every function selector is distinct.
        let mut seen = std::collections::HashSet::new();
        for tx in [&create, &join, &commit, &reveal, &timeout, &withdraw] {
            assert!(
                seen.insert(tx.data[..4].to_vec()),
                "selectors must be distinct"
            );
        }
    }

    #[test]
    fn shillbot_builders_encode_selectors_values_and_distinct_selectors() {
        let escrow = 1_000_000_000_000_000_000u128; // 1 ETH
        let create = build_shillbot_create_task(C, [0x51; 32], [0x52; 32], 1, 12_345, true, escrow);
        assert_eq!(create.to, C);
        assert_eq!(
            create.value,
            U256::from(escrow),
            "createTask carries the escrow"
        );
        assert_eq!(
            &create.data[..4],
            &IShillbotEscrow::createTaskCall::SELECTOR[..]
        );
        // selector(4) + 5 static head words.
        assert_eq!(create.data.len(), 4 + 5 * 32);

        let claim = build_shillbot_claim_task(C, 7);
        assert_eq!(claim.value, U256::ZERO);
        assert_eq!(
            &claim.data[..4],
            &IShillbotEscrow::claimTaskCall::SELECTOR[..]
        );

        let submit = build_shillbot_submit_work(C, 7, [0xC1; 32], [0xA1; 32]);
        assert_eq!(submit.value, U256::ZERO);
        assert_eq!(
            &submit.data[..4],
            &IShillbotEscrow::submitWorkCall::SELECTOR[..]
        );

        let approve = build_shillbot_approve_task(C, 7);
        assert_eq!(approve.value, U256::ZERO);
        assert_eq!(
            &approve.data[..4],
            &IShillbotEscrow::approveTaskCall::SELECTOR[..]
        );

        let verify = build_shillbot_verify_task_attested(C, 7, 1_000_000, [0x33; 65]);
        assert_eq!(verify.value, U256::ZERO, "verify relay is non-payable");
        assert_eq!(
            &verify.data[..4],
            &IShillbotEscrow::verifyTaskAttestedCall::SELECTOR[..]
        );
        // selector(4) + 3 head words (taskId, score, sig offset) + bytes tail
        // (len word + 65 bytes padded to 96).
        assert_eq!(verify.data.len(), 4 + 3 * 32 + 32 + 96);

        let bond = 2 * escrow;
        let challenge = build_shillbot_challenge_task(C, 7, bond);
        assert_eq!(
            challenge.value,
            U256::from(bond),
            "challengeTask carries the exact bond"
        );
        assert_eq!(
            &challenge.data[..4],
            &IShillbotEscrow::challengeTaskCall::SELECTOR[..]
        );

        let finalize = build_shillbot_finalize_task(C, 7);
        let default_resolve = build_shillbot_default_resolve(C, 7);
        let expire = build_shillbot_expire_task(C, 7);
        let withdraw = build_shillbot_withdraw(C);
        assert_eq!(finalize.value, U256::ZERO);
        assert_eq!(default_resolve.value, U256::ZERO);
        assert_eq!(expire.value, U256::ZERO);
        assert_eq!(withdraw.value, U256::ZERO);
        assert_eq!(withdraw.data.len(), 4, "withdraw is selector-only");

        // Every function selector is distinct.
        let mut seen = std::collections::HashSet::new();
        for tx in [
            &create,
            &claim,
            &submit,
            &approve,
            &verify,
            &challenge,
            &finalize,
            &default_resolve,
            &expire,
            &withdraw,
        ] {
            assert!(
                seen.insert(tx.data[..4].to_vec()),
                "selectors must be distinct"
            );
        }
    }

    #[test]
    fn shillbot_parts_match_typed_builders() {
        // The alloy-free parts flavor must produce byte-identical calldata +
        // value to the typed flavor for every builder (the MCP server relays
        // parts without an alloy dependency).
        let contract = [0x11u8; 20];
        let typed_addr = Address::from(contract);

        let pairs: [(UnsignedEvmCall, UnsignedEvmCall); 10] = [
            (
                build_shillbot_create_task_parts(
                    contract, [0x51; 32], [0x52; 32], 1, 12_345, true, 9,
                ),
                build_shillbot_create_task(typed_addr, [0x51; 32], [0x52; 32], 1, 12_345, true, 9),
            ),
            (
                build_shillbot_claim_task_parts(contract, 7),
                build_shillbot_claim_task(typed_addr, 7),
            ),
            (
                build_shillbot_submit_work_parts(contract, 7, [0xC1; 32], [0xA1; 32]),
                build_shillbot_submit_work(typed_addr, 7, [0xC1; 32], [0xA1; 32]),
            ),
            (
                build_shillbot_approve_task_parts(contract, 7),
                build_shillbot_approve_task(typed_addr, 7),
            ),
            (
                build_shillbot_verify_task_attested_parts(contract, 7, 1_000_000, [0x33; 65]),
                build_shillbot_verify_task_attested(typed_addr, 7, 1_000_000, [0x33; 65]),
            ),
            (
                build_shillbot_challenge_task_parts(contract, 7, 18),
                build_shillbot_challenge_task(typed_addr, 7, 18),
            ),
            (
                build_shillbot_finalize_task_parts(contract, 7),
                build_shillbot_finalize_task(typed_addr, 7),
            ),
            (
                build_shillbot_default_resolve_parts(contract, 7),
                build_shillbot_default_resolve(typed_addr, 7),
            ),
            (
                build_shillbot_expire_task_parts(contract, 7),
                build_shillbot_expire_task(typed_addr, 7),
            ),
            (
                build_shillbot_withdraw_parts(contract),
                build_shillbot_withdraw(typed_addr),
            ),
        ];
        for (parts, typed) in pairs {
            assert_eq!(parts.data, typed.data, "parts calldata must match typed");
            assert_eq!(parts.value, typed.value, "parts value must match typed");
            assert_eq!(parts.to, typed.to, "parts target must match typed");
        }
    }

    #[test]
    fn coordination_parts_match_typed_builders() {
        let contract = [0x11u8; 20];
        let g = [0xAA; 32];
        assert_eq!(
            build_create_game_parts(contract, g, [0xBB; 32], [0x07; 65], 7, [0x11; 20]).data,
            build_create_game(
                Address::from(contract),
                g,
                [0xBB; 32],
                [0x07; 65],
                7,
                Address::from([0x11; 20])
            )
            .data
        );
        assert_eq!(
            build_join_game_parts(contract, g, [0x33; 65], 7, [0x22; 20]).data,
            build_join_game(
                Address::from(contract),
                g,
                [0x33; 65],
                7,
                Address::from([0x22; 20])
            )
            .data
        );
        assert_eq!(
            build_commit_guess_parts(contract, g, [0xC1; 32]).data,
            build_commit_guess(Address::from(contract), g, [0xC1; 32]).data
        );
        assert_eq!(
            build_reveal_guess_parts(contract, g, [0xD0; 32], [0xE1; 32]).data,
            build_reveal_guess(Address::from(contract), g, [0xD0; 32], [0xE1; 32]).data
        );
        assert_eq!(
            build_resolve_timeout_parts(contract, g).data,
            build_resolve_timeout(Address::from(contract), g).data
        );
        assert_eq!(
            build_withdraw_parts(contract).data,
            build_withdraw(Address::from(contract)).data
        );
    }

    #[test]
    fn open_claim_and_settle_selector_parity_with_solidity_certlib() {
        // Canonical Solidity ABI signatures for CertLib.MatchLiveCert (with Leg),
        // CertLib.OutcomeCert, and CertLib.Checkpoint (10 fields including bytes32 rMatchup).
        const LEG_TUPLE: &str = "(bytes32,bytes32,bytes32,address,uint128,uint128)";
        let cert_tuple = format!(
            "(bytes32,uint64,bytes32,{LEG_TUPLE},{LEG_TUPLE},uint64,uint32,uint64,uint32,uint8)"
        );
        let cp_tuple = "(bytes32,uint8,bytes32,bytes32,uint8,uint8,uint8,uint8,bytes32,bytes32)";
        let oc_tuple = "(bytes32,bytes32,uint8,uint8,uint8,uint8,uint8,uint8,bytes32)";

        let open_claim_sig = format!("openClaim({cert_tuple},{cp_tuple},bytes[3],bytes[2])");
        let open_claim_expected =
            &chain_core::cert_schema::keccak256(open_claim_sig.as_bytes())[..4];
        assert_eq!(
            &CrossChainGame::openClaimCall::SELECTOR[..],
            open_claim_expected,
            "openClaim selector must match 10-field CertLib.Checkpoint"
        );

        let settle_sig = format!("settle({cert_tuple},{oc_tuple},bytes[3],bytes[3])");
        let settle_expected = &chain_core::cert_schema::keccak256(settle_sig.as_bytes())[..4];
        assert_eq!(
            &CrossChainGame::settleCall::SELECTOR[..],
            settle_expected,
            "settle selector must match CertLib.MatchLiveCert + OutcomeCert"
        );

        let lock_sig = format!("lockTranche({cert_tuple},bytes)");
        let lock_expected = &chain_core::cert_schema::keccak256(lock_sig.as_bytes())[..4];
        assert_eq!(
            &CrossChainGame::lockTrancheCall::SELECTOR[..],
            lock_expected,
            "lockTranche selector must match CertLib.MatchLiveCert"
        );

        // P0-07: cancelPending(bytes32) selector parity & zero-value encoding.
        let cancel_expected = &chain_core::cert_schema::keccak256(b"cancelPending(bytes32)")[..4];
        let contract = address!("0x1111111111111111111111111111111111111111");
        let game_id = [0x42u8; 32];
        let cancel_call = build_cancel_pending(contract, game_id);
        assert_eq!(cancel_call.to, contract);
        assert_eq!(cancel_call.value, U256::ZERO);
        assert_eq!(&cancel_call.data[..4], cancel_expected);
        assert_eq!(&cancel_call.data[4..36], &game_id);
    }

    fn sample_cert_parts() -> CertParts {
        CertParts {
            match_id: [0xAA; 32],
            tournament_id: 7,
            matchup_commitment: [0xBB; 32],
            leg_a: LegParts {
                chain_tag: [0x10; 32],
                contract: [0x11; 32],
                player: [0x12; 32],
                session_key: [0x13; 20],
                stake: 1,
                tranche: 2,
            },
            leg_b: LegParts {
                chain_tag: [0x20; 32],
                contract: [0x21; 32],
                player: [0x22; 32],
                session_key: [0x23; 20],
                stake: 1,
                tranche: 2,
            },
            quote_timestamp: 1,
            quote_max_age_secs: 2,
            match_deadline: 3,
            claim_window_secs: 4,
            a_is_p1: 1,
        }
    }

    fn sample_checkpoint_parts(step: u8, tag: u8) -> CheckpointParts {
        CheckpointParts {
            match_live_digest: [0xCC; 32],
            step_count: step,
            p1_commit: [tag; 32],
            p2_commit: [0xD2; 32],
            p1_guess: 1,
            p2_guess: 0,
            first_committer: 1,
            matchup_type: 1,
            transcript_hash: [0xEE; 32],
            r_matchup: [0xFF; 32],
        }
    }

    fn sample_checkpoint(step: u8, tag: u8) -> Checkpoint {
        sample_checkpoint_parts(step, tag).to_sol()
    }

    fn high_s_sig() -> [u8; 65] {
        let mut sig = canonical_sig(1, 27);
        sig[32..64].copy_from_slice(&SECP256K1_HALF_ORDER);
        sig[63] = 0xA1;
        sig
    }

    #[test]
    fn low05_watchtower_dispute_builders_selector_parity_parts_and_sig_validation() {
        const LEG_TUPLE: &str = "(bytes32,bytes32,bytes32,address,uint128,uint128)";
        let cert_tuple = format!(
            "(bytes32,uint64,bytes32,{LEG_TUPLE},{LEG_TUPLE},uint64,uint32,uint64,uint32,uint8)"
        );
        let cp_tuple = "(bytes32,uint8,bytes32,bytes32,uint8,uint8,uint8,uint8,bytes32,bytes32)";

        let open_sig = format!("openClaim({cert_tuple},{cp_tuple},bytes[3],bytes[2])");
        let supersede_sig = format!("supersedeClaim({cert_tuple},{cp_tuple},bytes[2])");
        let submit_eq_sig =
            format!("submitEquivocationProof({cert_tuple},{cp_tuple},{cp_tuple},bytes,bytes)");
        let local_eq_sig =
            format!("proveLocalEquivocation(bytes32,{cp_tuple},{cp_tuple},bytes,bytes)");
        let settle_claim_sig = "settleClaim(bytes32)";

        let contract_bytes = [0x11u8; 20];
        let contract = Address::from(contract_bytes);
        let match_id = [0xAA; 32];
        let live_sigs = [
            canonical_sig(1, 27),
            canonical_sig(2, 28),
            canonical_sig(3, 27),
        ];
        let cp_sigs = [canonical_sig(4, 28), canonical_sig(5, 27)];
        let sig_a = canonical_sig(6, 27);
        let sig_b = canonical_sig(7, 28);

        // 1) openClaim
        let open_typed = build_open_claim(
            contract,
            sample_cert(),
            sample_checkpoint(2, 0xA1),
            live_sigs.map(|s| s.to_vec()),
            cp_sigs.map(|s| s.to_vec()),
        )
        .unwrap();
        let open_parts = try_build_open_claim_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(2, 0xA1),
            live_sigs,
            cp_sigs,
        )
        .unwrap();
        assert_eq!(open_typed.data, open_parts.data);
        assert_eq!(open_typed.value, U256::ZERO);
        assert_eq!(
            &open_typed.data[..4],
            &chain_core::cert_schema::keccak256(open_sig.as_bytes())[..4]
        );

        // 2) supersedeClaim
        let sup_typed = build_supersede_claim(
            contract,
            sample_cert(),
            sample_checkpoint(4, 0xA2),
            cp_sigs.map(|s| s.to_vec()),
        )
        .unwrap();
        let sup_parts = try_build_supersede_claim_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(4, 0xA2),
            cp_sigs,
        )
        .unwrap();
        assert_eq!(sup_typed.data, sup_parts.data);
        assert_eq!(sup_typed.value, U256::ZERO);
        assert_eq!(
            &sup_typed.data[..4],
            &chain_core::cert_schema::keccak256(supersede_sig.as_bytes())[..4]
        );

        // 3) submitEquivocationProof
        let eq_typed = build_submit_equivocation_proof(
            contract,
            sample_cert(),
            sample_checkpoint(2, 0xA1),
            sample_checkpoint(2, 0xA2),
            sig_a.to_vec(),
            sig_b.to_vec(),
        )
        .unwrap();
        let eq_parts = try_build_submit_equivocation_proof_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(2, 0xA1),
            sample_checkpoint_parts(2, 0xA2),
            sig_a,
            sig_b,
        )
        .unwrap();
        assert_eq!(eq_typed.data, eq_parts.data);
        assert_eq!(eq_typed.value, U256::ZERO);
        assert_eq!(
            &eq_typed.data[..4],
            &chain_core::cert_schema::keccak256(submit_eq_sig.as_bytes())[..4]
        );

        // 4) proveLocalEquivocation
        let local_eq_typed = build_prove_local_equivocation(
            contract,
            match_id,
            sample_checkpoint(2, 0xB1),
            sample_checkpoint(2, 0xB2),
            sig_a.to_vec(),
            sig_b.to_vec(),
        )
        .unwrap();
        let local_eq_parts = try_build_prove_local_equivocation_parts(
            contract_bytes,
            match_id,
            sample_checkpoint_parts(2, 0xB1),
            sample_checkpoint_parts(2, 0xB2),
            sig_a,
            sig_b,
        )
        .unwrap();
        assert_eq!(local_eq_typed.data, local_eq_parts.data);
        assert_eq!(local_eq_typed.value, U256::ZERO);
        assert_eq!(
            &local_eq_typed.data[..4],
            &chain_core::cert_schema::keccak256(local_eq_sig.as_bytes())[..4]
        );

        // 5) settleClaim
        let settle_claim_typed = build_settle_claim(contract, match_id);
        let settle_claim_parts = build_settle_claim_parts(contract_bytes, match_id);
        assert_eq!(settle_claim_typed.data, settle_claim_parts.data);
        assert_eq!(settle_claim_typed.value, U256::ZERO);
        assert_eq!(
            &settle_claim_typed.data[..4],
            &chain_core::cert_schema::keccak256(settle_claim_sig.as_bytes())[..4]
        );
        assert_eq!(&settle_claim_typed.data[4..36], &match_id);

        // All 5 dispute selectors are mutually distinct.
        let mut seen = std::collections::HashSet::new();
        for tx in [
            &open_typed,
            &sup_typed,
            &eq_typed,
            &local_eq_typed,
            &settle_claim_typed,
        ] {
            assert!(seen.insert(tx.data[..4].to_vec()));
        }

        // Signature validation failures fail fast before RPC submission.
        let bad_sig = high_s_sig();
        let mut bad_live = live_sigs;
        bad_live[1] = bad_sig;
        assert!(try_build_open_claim_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(2, 0xA1),
            bad_live,
            cp_sigs,
        )
        .is_err());

        let mut bad_cp = cp_sigs;
        bad_cp[0] = canonical_sig(1, 0);
        assert!(try_build_open_claim_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(2, 0xA1),
            live_sigs,
            bad_cp,
        )
        .is_err());
        assert!(try_build_supersede_claim_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(4, 0xA2),
            bad_cp,
        )
        .is_err());

        assert!(build_submit_equivocation_proof(
            contract,
            sample_cert(),
            sample_checkpoint(2, 0xA1),
            sample_checkpoint(2, 0xA2),
            vec![1u8; 64],
            sig_b.to_vec(),
        )
        .is_err());
        assert!(try_build_submit_equivocation_proof_parts(
            contract_bytes,
            sample_cert_parts(),
            sample_checkpoint_parts(2, 0xA1),
            sample_checkpoint_parts(2, 0xA2),
            sig_a,
            bad_sig,
        )
        .is_err());

        assert!(try_build_prove_local_equivocation_parts(
            contract_bytes,
            match_id,
            sample_checkpoint_parts(2, 0xB1),
            sample_checkpoint_parts(2, 0xB2),
            bad_sig,
            sig_b,
        )
        .is_err());
        assert!(build_prove_local_equivocation(
            contract,
            match_id,
            sample_checkpoint(2, 0xB1),
            sample_checkpoint(2, 0xB2),
            sig_a.to_vec(),
            vec![],
        )
        .is_err());
    }

    #[test]
    fn low05_try_build_signed_calldata_builders_validate_eth_signature() {
        let contract_bytes = [0x11u8; 20];
        let contract = Address::from(contract_bytes);
        let good_sig = canonical_sig(0x22, 27);
        let bad_v = canonical_sig(0x22, 0);
        let bad_high_s = high_s_sig();
        let mut zero_r = good_sig;
        zero_r[..32].fill(0);

        // createMatch
        let cm_ok = try_build_create_match_parts(
            contract_bytes,
            [0xAA; 32],
            [0x01; 20],
            [0x02; 20],
            true,
            100,
            200,
            good_sig,
            1_000,
        )
        .unwrap();
        let cm_raw = build_create_match_parts(
            contract_bytes,
            [0xAA; 32],
            [0x01; 20],
            [0x02; 20],
            true,
            100,
            200,
            good_sig,
            1_000,
        );
        assert_eq!(cm_ok.data, cm_raw.data);
        assert_eq!(cm_ok.value, cm_raw.value);
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_create_match(
                contract,
                [0xAA; 32],
                Address::repeat_byte(1),
                Address::repeat_byte(2),
                true,
                100,
                200,
                bad,
                1_000,
            )
            .is_err());
        }

        // lockTranche
        let lt_ok =
            try_build_lock_tranche_parts(contract_bytes, sample_cert_parts(), good_sig).unwrap();
        let lt_raw = build_lock_tranche_parts(contract_bytes, sample_cert_parts(), good_sig);
        assert_eq!(lt_ok.data, lt_raw.data);
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_lock_tranche(contract, sample_cert(), bad).is_err());
        }

        // createGame
        let cg_ok = try_build_create_game_parts(
            contract_bytes,
            [0xAA; 32],
            [0xBB; 32],
            good_sig,
            5_000,
            [0x11; 20],
        )
        .unwrap();
        let cg_raw = build_create_game_parts(
            contract_bytes,
            [0xAA; 32],
            [0xBB; 32],
            good_sig,
            5_000,
            [0x11; 20],
        );
        assert_eq!(cg_ok.data, cg_raw.data);
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_create_game(
                contract,
                [0xAA; 32],
                [0xBB; 32],
                bad,
                5_000,
                Address::from([0x11; 20]),
            )
            .is_err());
        }

        // joinGame
        let jg_ok =
            try_build_join_game_parts(contract_bytes, [0xAA; 32], good_sig, 5_000, [0x22; 20])
                .unwrap();
        let jg_raw = build_join_game_parts(contract_bytes, [0xAA; 32], good_sig, 5_000, [0x22; 20]);
        assert_eq!(jg_ok.data, jg_raw.data);
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_join_game(
                contract,
                [0xAA; 32],
                bad,
                5_000,
                Address::from([0x22; 20]),
            )
            .is_err());
        }

        // verifyTaskAttested
        let vt_ok =
            try_build_shillbot_verify_task_attested_parts(contract_bytes, 7, 1_000_000, good_sig)
                .unwrap();
        let vt_raw =
            build_shillbot_verify_task_attested_parts(contract_bytes, 7, 1_000_000, good_sig);
        assert_eq!(vt_ok.data, vt_raw.data);
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_shillbot_verify_task_attested(contract, 7, 1_000_000, bad).is_err());
        }

        // SE-AUD-1/2: cancelTask, reclaimExpiredClaim, commitWork, submitCommittedWork
        let cancel_typed = build_shillbot_cancel_task(contract, 7);
        let cancel_parts = build_shillbot_cancel_task_parts(contract_bytes, 7);
        assert_eq!(cancel_typed.data, cancel_parts.data);
        assert_eq!(cancel_typed.value, U256::ZERO);
        assert_eq!(
            &cancel_typed.data[..4],
            &chain_core::cert_schema::keccak256(b"cancelTask(uint64)")[..4]
        );

        let reclaim_typed = build_shillbot_reclaim_expired_claim(contract, 7);
        let reclaim_parts = build_shillbot_reclaim_expired_claim_parts(contract_bytes, 7);
        assert_eq!(reclaim_typed.data, reclaim_parts.data);
        assert_eq!(reclaim_typed.value, U256::ZERO);
        assert_eq!(
            &reclaim_typed.data[..4],
            &chain_core::cert_schema::keccak256(b"reclaimExpiredClaim(uint64)")[..4]
        );

        let commit_typed = build_shillbot_commit_work(contract, 7, [0xC0; 32]);
        let commit_parts = build_shillbot_commit_work_parts(contract_bytes, 7, [0xC0; 32]);
        assert_eq!(commit_typed.data, commit_parts.data);
        assert_eq!(commit_typed.value, U256::ZERO);
        assert_eq!(
            &commit_typed.data[..4],
            &chain_core::cert_schema::keccak256(b"commitWork(uint64,bytes32)")[..4]
        );

        let scw_ok = try_build_shillbot_submit_committed_work_parts(
            contract_bytes,
            7,
            [0xC1; 32],
            [0xA1; 32],
            [0x51; 32],
            1_000_000,
            good_sig,
        )
        .unwrap();
        let scw_raw = build_shillbot_submit_committed_work(
            contract, 7, [0xC1; 32], [0xA1; 32], [0x51; 32], 1_000_000, good_sig,
        );
        assert_eq!(scw_ok.data, scw_raw.data);
        assert_eq!(scw_ok.value, U256::ZERO);
        assert_eq!(
            &scw_ok.data[..4],
            &chain_core::cert_schema::keccak256(
                b"submitCommittedWork(uint64,bytes32,bytes32,bytes32,uint64,bytes)"
            )[..4]
        );
        for bad in [bad_v, bad_high_s, zero_r] {
            assert!(try_build_shillbot_submit_committed_work(
                contract, 7, [0xC1; 32], [0xA1; 32], [0x51; 32], 1_000_000, bad,
            )
            .is_err());
        }
    }
}
