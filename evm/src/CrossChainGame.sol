// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Ownable2Step, Ownable} from "@openzeppelin/contracts/access/Ownable2Step.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {CertLib} from "./CertLib.sol";
import {VerifyLib} from "./VerifyLib.sol";
import {PullPayment} from "./base/PullPayment.sol";
import {AttesterGated} from "./base/AttesterGated.sol";
import {ChainTaggedUpgradeable} from "./base/ChainTaggedUpgradeable.sol";
import {Initializable} from "../lib/openzeppelin-contracts/contracts/proxy/utils/Initializable.sol";
import {UUPSUpgradeable} from "../lib/openzeppelin-contracts/contracts/proxy/utils/UUPSUpgradeable.sol";

/// @title CrossChainGame — EVM leg of cross-chain coordination-game matches
/// @notice One contract holds both the per-match native-ETH stake escrows and
///         the operator float pool: tranche locking is atomic with match
///         state (the load-bearing ordering invariant — a certificate without
///         an on-chain lock is inert), and there is a single reentrancy
///         surface. Design + panel-mandated requirements:
///         multichain/decision.md §4.1; reviews in multichain/reviews/.
///
///         Trust model ("no new trust roots"): settlement requires only
///         signatures from keys recorded at escrow time plus deadlines. The
///         operator's pool is on-chain collateral — its insolvency can only
///         pause NEW cross-chain matches (lockTranche fails), never take a
///         player's funds. Settlement and refunds are permissionless and
///         deliberately NOT pausable: players can always exit.
///
/// Match state machine (per leg; mirrored by the Solana XChainMatch PDA):
///
///   None ──createMatch──► Funded ──lockTranche──► Locked ──settle──► Settled
///            │ (player, stake)      (operator)      │   (terminal 3+3-sig)
///            │                                      │
///            │                                      ├─openClaim──► Claiming ──settleClaim──► ClaimSettled
///            │                                      │  (2-sig checkpoint)  │ (window expired)
///            │                                      │      supersede ◄─────┤ (higher stepCount)
///            │                                      │      equivocation ───┤ (proof updates best claim)
///            │                                      │      refundTimeout ───┤ (t > timeoutOpensAt)
///            │                                      │                       │  ──► ClaimSettled: realizes the
///            │                                      │                       │  best claim, identical to settleClaim
///            └─refundNoCert──► RefundedNoCert       │
///              (t > fundDeadline,                   └─refundTimeout──► RefundedTimeout
///               never locked)                         (t > matchDeadline + maxClaimWindow + 2·skew,
///                                                      nothing settled; tranche → poolFree)
///
///   refundTimeout also accepts Claiming: past the deadline it SETTLES the best
///   claim rather than refunding —  Claiming ─refundTimeout──► ClaimSettled.
///   The single Locked ──► RefundedTimeout edge above is only half of what that
///   function does.
contract CrossChainGame is
    Initializable,
    UUPSUpgradeable,
    Ownable2Step,
    PullPayment,
    Pausable,
    AttesterGated,
    ChainTaggedUpgradeable
{
    using CertLib for CertLib.MatchLiveCert;
    using CertLib for CertLib.Checkpoint;
    using CertLib for CertLib.OutcomeCert;

    enum Status {
        None,
        Funded,
        Locked,
        Claiming,
        Settled,
        ClaimSettled,
        RefundedNoCert,
        RefundedTimeout
    }

    struct Match {
        Status status;
        address player; // local player wallet (payout/refund recipient)
        address sessionKey; // local player's per-match secp key
        address counterSessionKey; // counterparty's session key (cert cross-check)
        bool playerIsP1; // local player's payoff-matrix seat
        bool localEquivocated; // local session key proven to double-sign
        bool counterEquivocated; // counterparty session key proven to double-sign
        uint128 stakeWei;
        uint128 trancheWei; // 0 until locked
        uint64 fundDeadline; // unix
        uint64 matchDeadline; // unix; must match the cert's value
        uint64 lockedAt; // unix; quote-freshness anchor
        uint64 claimWindowEnd; // anchored: matchDeadline + claimWindowSecs (identical on both legs)
        bytes32 matchLiveDigest; // pinned at first claim/settle
        uint8 bestStepCount;
        uint8 bestOutcomeKind;
        uint64 timeoutOpensAt; // refund backstop, snapshotted at lock so setConfig can't pull it earlier
    }

    // CHAIN_TAG (keccak256("eip155:84532") for Base Sepolia, from the chain
    // registry) lives in the ChainTagged base — immutable so a cert for
    // another chain can never execute here.

    mapping(bytes32 => Match) public matches;

    uint256 public poolFree;
    uint256 public poolLocked;
    /// Per-chain tournament pot accumulating homogeneous-outcome forfeits
    /// (the local analog of Tournament.prize_lamports).
    uint256 public prizePoolWei;

    // Pull-payment ledger (M1) — `withdrawable` / `_credit` / `withdraw()`
    // live in the shared PullPayment base: settle/refund CREDIT the player +
    // treasury instead of pushing ETH, so a recipient that reverts on receive
    // can never brick the state transition or strand the locked tranche.
    // Owner-controlled exits (poolWithdraw, withdrawPrizePool) stay push —
    // the owner chooses the address and a revert there is its own.

    address public treasury;
    uint16 public treasurySplitBps; // [2000, 8000], mirrors GlobalConfig bounds
    uint128 public stakeWei; // exact required stake (chain registry value)
    uint128 public maxTrancheWei; // per-match tranche clamp (panel req A3)
    uint32 public maxClaimWindowSecs;
    uint32 public skewMarginSecs;

    // M6 — rolling-24h aggregate tranche-lock cap. maxTrancheWei bounds ONE
    // match; this bounds how much of the float pool can be committed across a
    // day, so a leaked operator key can't lock+drain the whole pool faster than
    // detection + pause. Owner-tuned to the pool size (>= one max tranche).
    uint128 public dailyTrancheCapWei;
    uint128 public trancheLockedInWindow; // tranche locked since windowStart
    uint64 public trancheWindowStart; // unix start of the current 24h window
    uint32 private constant TRANCHE_WINDOW_SECS = 1 days;

    uint16 private constant MIN_SPLIT_BPS = 2000;
    uint16 private constant MAX_SPLIT_BPS = 8000;
    uint16 private constant BPS_DENOM = 10000;

    // Config sanity bounds (L1) — reject mis-set stakes/windows that would brick
    // play or over-expose the pool, without constraining the chosen $5 stake.
    uint128 private constant MIN_STAKE_WEI = 0.0001 ether; // dust floor
    uint128 private constant MAX_STAKE_WEI = 100 ether; // fat-finger cap
    uint32 private constant MIN_WINDOW_SECS = 60; // 1 minute
    uint32 private constant MAX_WINDOW_SECS = 30 days;
    uint128 private constant MAX_TRANCHE_MULTIPLE = 10; // maxTranche <= 10x stake
    // Protocol deadline upper bounds (N1, mirrors Solana xchain-core): prevent
    // a leaked operatorSigner key from pinning matches with centuries-long
    // deadlines that outlive incident response.
    uint64 private constant MAX_FUND_WINDOW_SECS = 7 days;
    uint64 private constant MAX_MATCH_DURATION_SECS = 14 days;
    // Fixed global late-mirror rebuttal & non-`LoseAll` settlement multiplier
    // (in multiples of `claimWindowSecs` after `matchDeadline`): step `k ∈ 0..=4`
    // closes at `D + (k + 1) * W`; late-mirror `LoseAll` opens/supersedes close
    // at `min(D + (k + 2) * W, D + 6 * W)`; rebuttals on a `lateMirrorClaim` leg
    // and non-`LoseAll` `settle()` close at `D + 6 * W`, leaving a full `W` for
    // opposite-leg downgrades before dispute close at `D + 7 * W`.
    uint256 private constant LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER = 6;
    // Fixed global dispute-close multiplier (in multiples of `claimWindowSecs`
    // after `matchDeadline`): `WinAll -> non-WinAll` downgrades and
    // counter-equivocation proofs close at `D + 7 * W`.
    uint256 private constant DISPUTE_CLOSE_WINDOW_MULTIPLIER = 7;
    // Fixed global settlement-open multiplier (in multiples of `claimWindowSecs`
    // after `matchDeadline`): un-equivocated `settleClaim` opens strictly after
    // `D + 8 * W`, separated from `D + 7 * W` by a full `W > 2 * skewMarginSecs`
    // so neither leg can ever settle while the opposite leg still accepts mutations.
    uint256 private constant MAX_CLAIM_WINDOW_MULTIPLIER = 8;

    event MatchCreated(bytes32 indexed matchId, address indexed player, uint128 stakeWei);
    event TrancheLocked(bytes32 indexed matchId, uint128 trancheWei);
    event MirrorLockClamped(bytes32 indexed matchId, uint128 signedTranche, uint128 lockedTranche);
    event ShortfallRecorded(bytes32 indexed matchId, address indexed player, uint128 shortfallWei);
    event ShortfallClaimed(address indexed player, uint256 amount);
    event Settled(bytes32 indexed matchId, uint8 outcomeKind, uint256 toPlayer, uint256 toTreasury);
    event ClaimOpened(bytes32 indexed matchId, uint8 claimedOutcome, uint64 claimWindowEnd);
    event ClaimSuperseded(bytes32 indexed matchId, uint8 stepCount, uint8 claimedOutcome);
    event EquivocationProven(bytes32 indexed matchId, address equivocator, uint8 newBestOutcome);
    event LocalEquivocationProven(bytes32 indexed matchId, address indexed equivocator, uint8 newBestOutcome);
    event ClaimSettled(bytes32 indexed matchId, uint8 outcomeKind, uint256 toPlayer);
    event Refunded(bytes32 indexed matchId, Status kind, uint256 toPlayer);
    event PoolDeposited(address indexed from, uint256 amount);
    event PoolWithdrawn(uint256 amount);
    /// @notice Owner moved accrued prize-pool ETH out of the contract.
    /// Mirrors CoordinationGame's event: every value-moving owner call must
    /// leave an on-chain record, or an indexer sees the balance drop with no
    /// attributable cause.
    event PrizePoolWithdrawn(address indexed to, uint256 amount);
    event ConfigUpdated();
    event LockOperatorUpdated(address indexed lockOperator);

    error InvalidStatus();
    error BadSignature();
    error CertMismatch();
    error StaleQuote();
    error DeadlineNotReached();
    error DeadlinePassed();
    error PoolInsufficient();
    error TrancheTooLarge();
    error BadOutcome();
    error BadConfig();
    error DailyTrancheCapExceeded();
    error ShortfallOutstanding();
    error UnauthorizedPoolFunder();

    /// @dev Locks the implementation so it can never be initialized directly —
    ///      only through a proxy. Mirrors CoordinationGameV4.
    constructor() Ownable(msg.sender) {
        _disableInitializers();
    }

    /// @notice Initialize the proxy. Replaces the pre-UUPS constructor; the
    ///         chain tag is now STORAGE (set here) rather than an immutable, so
    ///         one implementation can back per-chain proxies.
    function initialize(
        bytes32 chainTag_,
        address initialOwner,
        address operatorSigner_,
        address treasury_,
        uint16 treasurySplitBps_,
        uint128 stakeWei_,
        uint128 maxTrancheWei_,
        uint128 dailyTrancheCapWei_,
        uint32 maxClaimWindowSecs_,
        uint32 skewMarginSecs_
    ) external initializer {
        _validateConfig(
            initialOwner,
            operatorSigner_,
            treasury_,
            treasurySplitBps_,
            stakeWei_,
            maxTrancheWei_,
            dailyTrancheCapWei_,
            maxClaimWindowSecs_,
            skewMarginSecs_
        );
        _transferOwnership(initialOwner);
        _setChainTag(chainTag_);
        _setAuthorizedSigner(operatorSigner_);
        treasury = treasury_;
        treasurySplitBps = treasurySplitBps_;
        stakeWei = stakeWei_;
        maxTrancheWei = maxTrancheWei_;
        dailyTrancheCapWei = dailyTrancheCapWei_;
        maxClaimWindowSecs = maxClaimWindowSecs_;
        skewMarginSecs = skewMarginSecs_;
    }

    /// @dev Only the owner may upgrade — the single most dangerous function on
    ///      the contract: it can replace all logic and so reach the float pool
    ///      and every escrowed stake.
    function _authorizeUpgrade(address) internal override onlyOwner {}

    /// @dev Renouncing ownership would permanently brick UUPS upgrades and
    ///      float/config governance; forbid it explicitly (EVM-10).
    function renounceOwnership() public pure override {
        revert BadConfig();
    }

    /// @dev Preserve key separation across ownership transfers: the incoming
    ///      owner must never coincide with the active operatorSigner (EVM-10).
    function acceptOwnership() public override {
        super.acceptOwnership();
        if (owner() == operatorSigner()) revert BadConfig();
    }

    /// @notice Dedicated secp256k1 certificate signer — NOT the owner EOA and
    ///         not the Solana upgrade authority (key-separation requirement).
    ///         Stored in the AttesterGated base.
    function operatorSigner() public view returns (address) {
        return _authorizedSignerAddr();
    }

    /// @dev The single config-bounds gate, shared by the constructor and
    ///      setConfig so the two paths can never accept divergent values.
    function _validateConfig(
        address owner_,
        address operatorSigner_,
        address treasury_,
        uint16 treasurySplitBps_,
        uint128 stakeWei_,
        uint128 maxTrancheWei_,
        uint128 dailyTrancheCapWei_,
        uint32 maxClaimWindowSecs_,
        uint32 skewMarginSecs_
    ) private pure {
        if (owner_ == address(0) || operatorSigner_ == address(0) || treasury_ == address(0)) revert BadConfig();
        // Key separation (decision.md trust model): the certificate signer must
        // be a dedicated key, never the owner/upgrade authority or the treasury,
        // so operator compromise can't also move governance or treasury funds.
        if (operatorSigner_ == owner_ || operatorSigner_ == treasury_) revert BadConfig();
        if (treasurySplitBps_ < MIN_SPLIT_BPS || treasurySplitBps_ > MAX_SPLIT_BPS) revert BadConfig();
        // Bounds (L1): stake, tranche-vs-stake, and the two windows.
        if (stakeWei_ < MIN_STAKE_WEI || stakeWei_ > MAX_STAKE_WEI) revert BadConfig();
        if (maxTrancheWei_ < stakeWei_ || maxTrancheWei_ > stakeWei_ * MAX_TRANCHE_MULTIPLE) {
            revert BadConfig();
        }
        // The daily cap must admit at least one max-tranche match (else no
        // cross-chain match could ever lock), and is the pool-blast-radius knob.
        if (dailyTrancheCapWei_ < maxTrancheWei_) revert BadConfig();
        if (maxClaimWindowSecs_ < MIN_WINDOW_SECS || maxClaimWindowSecs_ > MAX_WINDOW_SECS) revert BadConfig();
        if (skewMarginSecs_ < MIN_WINDOW_SECS || skewMarginSecs_ > MAX_WINDOW_SECS) revert BadConfig();
        // F3-5: lockTranche requires `2 * skewMarginSecs < claimWindowSecs <= maxClaimWindowSecs`,
        // so forbid misconfigurations where no valid claimWindowSecs can exist.
        if (uint256(maxClaimWindowSecs_) <= 2 * uint256(skewMarginSecs_)) revert BadConfig();
    }

    // ---------------------------------------------------------------------
    // Match lifecycle — funding and locking
    // ---------------------------------------------------------------------

    /// @notice Player escrows the exact stake for a matchmaker-assigned
    ///         match ID. Pausable (kill switch for NEW matches only).
    function createMatch(
        bytes32 matchId,
        address sessionKey,
        address counterSessionKey,
        bool playerIsP1,
        uint64 fundDeadline,
        uint64 matchDeadline,
        bytes calldata operatorSig
    ) external payable whenNotPaused {
        Match storage m = matches[matchId];
        if (m.status != Status.None) revert InvalidStatus();
        if (msg.value != stakeWei) revert BadConfig();
        if (sessionKey == address(0) || counterSessionKey == address(0)) revert BadConfig();
        // The two seats must be distinct keys: the equivocation logic and
        // the dual-signature cert model assume two independent parties.
        if (sessionKey == counterSessionKey) revert BadConfig();
        if (fundDeadline <= block.timestamp || matchDeadline <= fundDeadline) revert DeadlinePassed();
        if (
            uint256(fundDeadline) > block.timestamp + uint256(MAX_FUND_WINDOW_SECS)
                || uint256(matchDeadline) > block.timestamp + uint256(MAX_MATCH_DURATION_SECS)
        ) revert BadConfig();
        // Operator authorization (M4): the matchmaker signs the exact creation —
        // matchId BOUND to msg.sender, session keys, seat, and deadlines — so a
        // griefer can't squat a paired matchId with their own params before the
        // assigned player funds (a squat would force the legit createMatch to
        // revert on the now-occupied id). msg.sender in the digest ties the sig to
        // the one authorized player; it can't be replayed by anyone else.
        bytes32 digest = keccak256(
            abi.encode(
                block.chainid,
                address(this),
                matchId,
                msg.sender,
                sessionKey,
                counterSessionKey,
                playerIsP1,
                fundDeadline,
                matchDeadline
            )
        );
        _requireOperatorSig(digest, operatorSig);

        m.status = Status.Funded;
        m.player = msg.sender;
        m.sessionKey = sessionKey;
        m.counterSessionKey = counterSessionKey;
        m.playerIsP1 = playerIsP1;
        m.stakeWei = uint128(msg.value);
        m.fundDeadline = fundDeadline;
        m.matchDeadline = matchDeadline;
        matchSkewMarginSecs[matchId] = skewMarginSecs;
        matchMaxClaimWindowSecs[matchId] = maxClaimWindowSecs;
        matchOperatorSigner[matchId] = operatorSigner();
        matchMaxTrancheWei[matchId] = maxTrancheWei;
        emit MatchCreated(matchId, msg.sender, uint128(msg.value));
    }

    /// @notice Permissionless tranche lock. Anyone may submit + pay gas; the
    ///         authorization is the operator's match-live signature over the
    ///         cert (the same signature relayed at pairing — no new operator
    ///         action). The locked amount is `cert.legB.tranche`, so the
    ///         operator commits the exact tranche by signing the cert. MUST
    ///         land (and be quorum-verified by clients at the finalized tag)
    ///         before settle, which requires Locked.
    /// @dev Gas is the caller's cost by default; the operator never pays to
    ///      run this. Optional protocol gas subsidy routes through the
    ///      reputation graph program, not an owner wallet.
    function lockTranche(CertLib.MatchLiveCert calldata cert, bytes calldata operatorSig) external {
        Match storage m = matches[cert.matchId];
        if (m.status != Status.Funded) revert InvalidStatus();

        // Split lock window (W2-CRIT-1 / E1-1 / F2-1 / F3-1 / F-P0-02 / F-02 / Conjecture-1 Bug #2):
        // - Dedicated `lockOperator` (distinct from `operatorSigner()`) or `owner()`
        //   gets an exclusive mirror-lock grace window `(fundDeadline - W, fundDeadline]`
        //   (`W = cert.claimWindowSecs > 2*matchSkew`) up to `block.timestamp <= m.fundDeadline`,
        //   where ONLY `isOperator && inExclusiveMirrorWindow` bypasses `whenNotPaused`,
        //   `dailyTrancheCapWei`, and `PoolInsufficient` (clamping to available `poolFree`
        //   net of `totalShortfallWei`) so an incident pause or cap/float saturation can
        //   never orphan an already-locked opposite leg while `refundNoCert` remains
        //   unpaused, and operators retain a full `W` mirror-lock window under per-chain
        //   UTC clock skew `|t_i - tau| <= S` and single-chain censorship `C`.
        // - Outside `inExclusiveMirrorWindow` (normal locks), EVERY caller — including
        //   `operatorSigner()`, `lockOperator`, and `owner()` — is strictly bound by
        //   `whenNotPaused`, `dailyTrancheCapWei`, and `poolFree >= totalShortfallWei + trancheWei`.
        // - Cert binding, operator signature, and `claimWindowSecs` bounds
        //   (`2*matchSkew < W <= matchMaxClaimWindow`) are validated BEFORE computing
        //   `inExclusiveMirrorWindow` or bypassing `_requireNotPaused()`, so an
        //   unauthenticated or bogus `claimWindowSecs` can never trigger the exclusive window.
        bool isOperator = msg.sender == owner() || (lockOperator != address(0) && msg.sender == lockOperator);
        uint32 matchSkew = matchSkewMarginSecs[cert.matchId];
        if (matchSkew == 0) matchSkew = skewMarginSecs;
        uint64 matchMaxClaimWindow = matchMaxClaimWindowSecs[cert.matchId];
        if (matchMaxClaimWindow == 0) matchMaxClaimWindow = maxClaimWindowSecs;

        CertLib.Leg calldata leg = cert.legB; // leg B is ALWAYS the EVM leg
        // Bind the cert to the funded match — identical to _verifyMatchLive
        // EXCEPT leg.tranche and m.lockedAt, which THIS call is what sets.
        if (
            leg.chainTag != chainTag || leg.contractId != _contractIdWord()
                || leg.player != bytes32(uint256(uint160(m.player))) || leg.sessionKey != m.sessionKey
                || cert.legA.sessionKey != m.counterSessionKey || leg.stake != m.stakeWei
                || cert.matchDeadline != m.matchDeadline || cert.aIsP1 > 1 || (cert.aIsP1 == 1) == m.playerIsP1
        ) revert CertMismatch();

        // Validate `cert.claimWindowSecs` against the create-time snapshotted bounds
        // AND verify the operator's signature over `cert` BEFORE computing
        // `inExclusiveMirrorWindow` or checking `_requireNotPaused()`.
        uint64 snapClaimWindowEnd =
            _claimWindowEnd(m.matchDeadline, cert.claimWindowSecs, matchMaxClaimWindow, matchSkew);
        bytes32 liveDigest = cert.matchLiveDigest();
        _requireMatchOperatorSig(cert.matchId, liveDigest, operatorSig);

        bool inExclusiveMirrorWindow =
            uint256(block.timestamp) + uint256(cert.claimWindowSecs) > uint256(m.fundDeadline);
        bool isExclusiveMirrorLock = isOperator && inExclusiveMirrorWindow;
        if (!isExclusiveMirrorLock) _requireNotPaused();

        if (isOperator) {
            if (block.timestamp > m.fundDeadline || block.timestamp >= m.matchDeadline) {
                revert DeadlinePassed();
            }
        } else {
            uint256 quoteValidUntil = uint256(cert.quoteTimestamp) + cert.quoteMaxAgeSecs;
            if (quoteValidUntil < block.timestamp) revert StaleQuote();
            if (
                block.timestamp > m.fundDeadline || inExclusiveMirrorWindow || quoteValidUntil > m.fundDeadline
                    || block.timestamp >= m.matchDeadline
            ) revert DeadlinePassed();
        }

        uint128 signedTranche = leg.tranche;
        if (signedTranche == 0) revert BadConfig();
        uint128 trancheWei = signedTranche;
        if (trancheWei > _matchMaxTrancheWei(cert.matchId)) revert TrancheTooLarge();
        uint256 availForLock = poolFree > totalShortfallWei ? poolFree - totalShortfallWei : 0;
        if (availForLock < trancheWei) {
            // P0-06 / CHAIN-3: Owed player shortfalls (`totalShortfallWei`) are
            // strictly senior to new tranche locks. Non-operators and early locks
            // revert `PoolInsufficient`; operator exclusive mirror-locks clamp to
            // `availForLock` (poolFree net of `totalShortfallWei`) and track the
            // unsettled deficit in `totalPendingShortfallWei`.
            if (!isExclusiveMirrorLock) revert PoolInsufficient();
            trancheWei = uint128(availForLock);
            uint128 shortfall = signedTranche - trancheWei;
            mirrorLockClamped[cert.matchId] = true;
            matchShortfallWei[cert.matchId] = shortfall;
            totalPendingShortfallWei += shortfall;
            emit MirrorLockClamped(cert.matchId, signedTranche, trancheWei);
        }

        // M6 / F-02: enforce the rolling-24h aggregate tranche-lock cap for ALL
        // callers outside `inExclusiveMirrorWindow` (including `operatorSigner()`,
        // `lockOperator`, and `owner()`), exempting ONLY `isOperator &&
        // inExclusiveMirrorWindow` so unsynchronized cross-chain cap rollovers can
        // never orphan an already-locked opposite leg. Exclusive mirror-locks still
        // accrue into `trancheLockedInWindow` (saturating at uint128.max).
        bool newWindow = block.timestamp >= uint256(trancheWindowStart) + TRANCHE_WINDOW_SECS;
        uint256 windowLocked = newWindow ? 0 : trancheLockedInWindow;
        uint256 nextWindowLocked = windowLocked + trancheWei;
        if (!isExclusiveMirrorLock && nextWindowLocked > dailyTrancheCapWei) revert DailyTrancheCapExceeded();

        poolFree -= trancheWei;
        poolLocked += trancheWei;
        if (newWindow) trancheWindowStart = uint64(block.timestamp);
        trancheLockedInWindow = nextWindowLocked > type(uint128).max ? type(uint128).max : uint128(nextWindowLocked);
        m.trancheWei = trancheWei;
        m.lockedAt = uint64(block.timestamp);
        // Snapshot the refund backstop from the create-time match config
        // (with fallback to live config for pre-upgrade funded matches), so a
        // later setConfig that lowers maxClaimWindowSecs/skew cannot orphan an
        // already-funded match or pull opensAt ahead of an open claim's window.
        // Multiplying by MAX_CLAIM_WINDOW_MULTIPLIER (8) covers the unified
        // 8-window dispute schedule (`D + 6*W` late-mirror rebuttal, `D + 7*W`
        // dispute close, `D + 8*W` settleClaim open), preserving the cross-leg
        // no-race inequality even while this leg remains Locked.
        uint256 timeoutOpensAt256 = uint256(m.matchDeadline) + MAX_CLAIM_WINDOW_MULTIPLIER
            * uint256(matchMaxClaimWindow) + 2 * uint256(matchSkew);
        if (timeoutOpensAt256 > type(uint64).max) revert BadConfig();
        m.timeoutOpensAt = uint64(timeoutOpensAt256);
        // Snapshot the validated claim window end (computed above before
        // `inExclusiveMirrorWindow` / `_requireNotPaused()`).
        m.claimWindowEnd = snapClaimWindowEnd;
        // Snapshot the operator-signed cert digest (NEW-CRIT-01) so openClaim,
        // supersedeClaim, and submitEquivocationProof cannot substitute a
        // different unauthenticated cert while Status == Locked.
        m.matchLiveDigest = liveDigest;
        m.status = Status.Locked;
        emit TrancheLocked(cert.matchId, trancheWei);
    }

    // ---------------------------------------------------------------------
    // Settlement — terminal certificates (instant path)
    // ---------------------------------------------------------------------

    /// @notice Permissionless settlement against a fully co-signed pair:
    ///         match-live cert + outcome cert, each signed by both player
    ///         session keys AND the operator signer (3+3 signatures).
    /// @param liveSigs [legA session, legB session, operator] over the
    ///        match-live digest; ocSigs same order over the outcome digest.
    function settle(
        CertLib.MatchLiveCert calldata cert,
        CertLib.OutcomeCert calldata oc,
        bytes[3] calldata liveSigs,
        bytes[3] calldata ocSigs
    ) external nonReentrant {
        Match storage m = matches[cert.matchId];
        if (m.status != Status.Locked && m.status != Status.Claiming) revert InvalidStatus();
        Result outcomeResult = _classify(oc.outcomeKind, m.playerIsP1);
        bool localEq = localEquivocated[cert.matchId] || m.localEquivocated;
        // CRIT-1: Any 3-of-3 co-signed OutcomeCert overrides counterEquivocated
        // Claiming, and a local LoseAll OutcomeCert overrides even localEquivocated
        // Claiming (routing 100% of stake to the float pool instead of treasury/prize).
        bool canSettleFromClaiming = m.status == Status.Claiming && (!localEq || outcomeResult == Result.LoseAll);
        if (m.status != Status.Locked && !canSettleFromClaiming) revert InvalidStatus();

        bytes32 liveDigest = _verifyMatchLive(m, cert, liveSigs);
        if (liveDigest != m.matchLiveDigest) revert CertMismatch();

        // Outcome must bind the exact match-live cert and be terminal, or
        // be an operator-co-signed timeout outcome.
        if (oc.matchLiveDigest != liveDigest || oc.matchId != cert.matchId) revert CertMismatch();
        if (oc.stepCount != CertLib.TERMINAL_STEP_COUNT && !CertLib.isTimeoutKind(oc.outcomeKind)) {
            revert BadOutcome();
        }
        // CRIT-1 / CHAIN-1 / N2 / Conjecture-1 Bug #1 + Attack 1C' fix:
        // - Terminal non-LoseAll settle() outcomes (WinAll, KeepStake, HalfBack,
        //   ForfeitToTreasury) close at `_effectiveRebuttalCloseDeadline`
        //   (`min(_effectiveDisputeCloseDeadline - W, D + 6*W)`).
        // - Past `_effectiveRebuttalCloseDeadline`, a verified 3-of-3 non-WinAll,
        //   non-LoseAll OutcomeCert may STILL non-terminally downgrade an active
        //   `Claiming(WinAll)` leg (including `counterEquivocated` `bestStepCount == 255`)
        //   to `Claiming(!WinAll)` without moving funds or closing `proveLocalEquivocation`.
        // - Local LoseAll (100% float reimbursement) remains allowed terminally past `D + 6*W`.
        bool pastRebuttal = outcomeResult != Result.LoseAll
            && block.timestamp > _effectiveRebuttalCloseDeadline(m, cert.claimWindowSecs);
        if (pastRebuttal) {
            if (
                m.status != Status.Claiming || localEq || _classify(m.bestOutcomeKind, m.playerIsP1) != Result.WinAll
                    || outcomeResult == Result.WinAll
            ) {
                revert DeadlinePassed();
            }
        }
        bytes32 ocDigest = oc.outcomeDigest();
        _requireSigner(ocDigest, ocSigs[0], cert.legA.sessionKey);
        _requireSigner(ocDigest, ocSigs[1], cert.legB.sessionKey);
        _requireMatchOperatorSig(cert.matchId, ocDigest, ocSigs[2]);

        if (pastRebuttal) {
            m.bestOutcomeKind = oc.outcomeKind;
            if (m.bestStepCount < CertLib.TERMINAL_STEP_COUNT) {
                m.bestStepCount = CertLib.TERMINAL_STEP_COUNT;
            }
            m.matchLiveDigest = liveDigest;
            emit ClaimSuperseded(cert.matchId, m.bestStepCount, m.bestOutcomeKind);
            return;
        }

        m.status = Status.Settled;
        m.matchLiveDigest = liveDigest;
        (uint256 toPlayer, uint256 toTreasury) = _execute(cert.matchId, m, oc.outcomeKind);
        emit Settled(cert.matchId, oc.outcomeKind, toPlayer, toTreasury);
    }

    // ---------------------------------------------------------------------
    // Settlement — contested/timeout claims (optimistic path)
    // ---------------------------------------------------------------------

    /// @notice Open a claim with the latest both-player-co-signed
    ///         checkpoint when the counterparty stalls. Inside the fixed global
    ///         step window (`block.timestamp <= D + (stepCount + 1) * W`), any
    ///         valid checkpoint is accepted. Inside the post-step cross-leg
    ///         mirror window (`D + (stepCount + 1) * W < block.timestamp <= min(D + (stepCount + 2) * W, D + 6 * W)`),
    ///         ONLY a local `LoseAll` forfeiture (exact mirror of a `WinAll`
    ///         claim opened/superseded on the opposite chain under clock skew
    ///         or relay delay) is accepted, and `lateMirrorClaim[matchId]` is
    ///         set so subsequent supersedes can never draw operator float.
    function openClaim(
        CertLib.MatchLiveCert calldata cert,
        CertLib.Checkpoint calldata cp,
        bytes[3] calldata liveSigs,
        bytes[2] calldata cpSigs
    ) external {
        Match storage m = matches[cert.matchId];
        if (m.status != Status.Locked || localEquivocated[cert.matchId] || m.localEquivocated) revert InvalidStatus();
        if (block.timestamp > m.timeoutOpensAt) revert DeadlinePassed();

        bytes32 liveDigest = _verifyMatchLive(m, cert, liveSigs);
        if (liveDigest != m.matchLiveDigest) revert CertMismatch();
        if (cp.matchLiveDigest != liveDigest) revert CertMismatch();
        if (cp.stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        uint64 stepEnd = _stepClaimDeadline(m.matchDeadline, cert.claimWindowSecs, cp.stepCount);
        bool isLateMirror = block.timestamp > stepEnd;
        if (isLateMirror && block.timestamp > _effectiveLateMirrorOpenDeadline(m, cert.claimWindowSecs, cp.stepCount)) {
            revert DeadlinePassed();
        }
        _verifyCheckpoint(cert, cp, cpSigs);
        _verifyMatchupBinding(cp, cert.matchupCommitment);

        uint8 claimedOutcome = CertLib.deriveClaimOutcome(cp);
        if (isLateMirror) {
            if (_classify(claimedOutcome, m.playerIsP1) != Result.LoseAll) revert DeadlinePassed();
            lateMirrorClaim[cert.matchId] = true;
        }

        m.status = Status.Claiming;
        m.matchLiveDigest = liveDigest;
        m.bestStepCount = cp.stepCount;
        m.bestOutcomeKind = claimedOutcome;
        emit ClaimOpened(cert.matchId, m.bestOutcomeKind, m.claimWindowEnd);
    }

    /// @dev Caps a `WinAll` outcome to `HOMOG_BOTH_CORRECT` (`KeepStake`) for
    ///      late rebuttals past `stepEnd(cp.stepCount)` on a `lateMirrorClaim`
    ///      leg (Branch C of `supersedeClaim`). Guarantees zero operator-float
    ///      draw on late rebuttals while letting an honest player recover 100%
    ///      of their stake against stale claims.
    function _capLateMirrorOutcome(bytes32 matchId, uint8 outcomeKind, bool localIsP1) private view returns (uint8) {
        if (lateMirrorClaim[matchId] && _classify(outcomeKind, localIsP1) == Result.WinAll) {
            return CertLib.HOMOG_BOTH_CORRECT;
        }
        return outcomeKind;
    }

    /// @dev Fixed global step deadline `matchDeadline + (stepCount + 1) * claimWindowSecs`
    ///      for `stepCount ∈ 0..=TERMINAL_STEP_COUNT` (identical on both legs; guarantees
    ///      every higher step or equivocation proof a full `>= claimWindowSecs` response
    ///      window without any local-timestamp drift across chains).
    function _stepClaimDeadline(uint64 matchDeadline, uint32 claimWindowSecs, uint8 stepCount)
        private
        pure
        returns (uint64)
    {
        if (stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        uint256 end256 = uint256(matchDeadline) + (uint256(stepCount) + 1) * uint256(claimWindowSecs);
        if (end256 > type(uint64).max) revert BadConfig();
        return uint64(end256);
    }

    /// @dev Fixed global late-mirror rebuttal deadline `matchDeadline + 6 * claimWindowSecs`,
    ///      capping both late-mirror `LoseAll` opens/supersedes and honest rebuttals
    ///      on a `lateMirrorClaim` leg so opposite-leg `WinAll -> non-WinAll`
    ///      downgrades retain a full `>= claimWindowSecs` window before `D + 7 * W`.
    function _lateMirrorRebuttalDeadline(uint64 matchDeadline, uint32 claimWindowSecs) private pure returns (uint64) {
        uint256 end256 = uint256(matchDeadline) + LATE_MIRROR_REBUTTAL_WINDOW_MULTIPLIER * uint256(claimWindowSecs);
        if (end256 > type(uint64).max) revert BadConfig();
        return uint64(end256);
    }

    /// @dev Fixed global late-mirror `openClaim` / `LoseAll` supersede cap
    ///      `min(D + (k + 2) * W, D + 6 * W)` (HIGH-01 / F-03): strictly
    ///      `<= _lateMirrorRebuttalDeadline` (`D + 6 * W`), never `timeoutOpensAt`.
    function _lateMirrorOpenDeadline(uint64 matchDeadline, uint32 claimWindowSecs, uint8 stepCount)
        private
        pure
        returns (uint64)
    {
        if (stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        uint256 stepPlusTwo = uint256(matchDeadline) + (uint256(stepCount) + 2) * uint256(claimWindowSecs);
        uint256 lateRebuttalClose = uint256(_lateMirrorRebuttalDeadline(matchDeadline, claimWindowSecs));
        uint256 cap = stepPlusTwo < lateRebuttalClose ? stepPlusTwo : lateRebuttalClose;
        if (cap > type(uint64).max) revert BadConfig();
        return uint64(cap);
    }

    /// @dev Fixed global dispute-close deadline `matchDeadline + 7 * claimWindowSecs`,
    ///      after which neither leg may accept `supersedeClaim`, non-`LoseAll`
    ///      `settle()`, or `submitEquivocationProof`.
    function _disputeCloseDeadline(uint64 matchDeadline, uint32 claimWindowSecs) private pure returns (uint64) {
        uint256 end256 = uint256(matchDeadline) + DISPUTE_CLOSE_WINDOW_MULTIPLIER * uint256(claimWindowSecs);
        if (end256 > type(uint64).max) revert BadConfig();
        return uint64(end256);
    }

    /// @dev Per-match effective dispute-close deadline (N2): derives from the
    ///      match's snapshotted `m.claimWindowEnd` via
    ///      `min(m.claimWindowEnd - claimWindowSecs, _disputeCloseDeadline(D, W))`
    ///      so BOTH pre-upgrade legs (`claimWindowEnd == D + 7*W` -> `D + 6*W`)
    ///      AND post-upgrade legs (`claimWindowEnd == D + 8*W` -> `D + 7*W`)
    ///      unconditionally preserve a full `W > 2*S` gap before `settleClaim`.
    function _effectiveDisputeCloseDeadline(Match storage m, uint32 claimWindowSecs) private view returns (uint64) {
        uint64 canonical = _disputeCloseDeadline(m.matchDeadline, claimWindowSecs);
        if (m.claimWindowEnd < claimWindowSecs) revert BadConfig();
        uint64 snapGapBound = m.claimWindowEnd - claimWindowSecs;
        return snapGapBound < canonical ? snapGapBound : canonical;
    }

    /// @dev Per-match effective late-mirror rebuttal deadline (N2): takes
    ///      `min(_effectiveDisputeCloseDeadline - W, _lateMirrorRebuttalDeadline(D, W))`
    ///      so BOTH pre-upgrade (`D + 5*W`) and post-upgrade (`D + 6*W`) legs
    ///      preserve a full `W` between late-mirror rebuttal and dispute close.
    function _effectiveRebuttalCloseDeadline(Match storage m, uint32 claimWindowSecs) private view returns (uint64) {
        uint64 effDispute = _effectiveDisputeCloseDeadline(m, claimWindowSecs);
        if (effDispute < claimWindowSecs) revert BadConfig();
        uint64 snapRebuttal = effDispute - claimWindowSecs;
        uint64 canonical = _lateMirrorRebuttalDeadline(m.matchDeadline, claimWindowSecs);
        return snapRebuttal < canonical ? snapRebuttal : canonical;
    }

    /// @dev Per-match effective late-mirror open/LoseAll-supersede deadline (N2):
    ///      clamps `_lateMirrorOpenDeadline(D, W, stepCount)` to
    ///      `_effectiveDisputeCloseDeadline(m, W)` so pre-upgrade legs never
    ///      accept late-mirror mutations past `m.claimWindowEnd - W`.
    function _effectiveLateMirrorOpenDeadline(Match storage m, uint32 claimWindowSecs, uint8 stepCount)
        private
        view
        returns (uint64)
    {
        uint64 canonical = _lateMirrorOpenDeadline(m.matchDeadline, claimWindowSecs, stepCount);
        uint64 effDispute = _effectiveDisputeCloseDeadline(m, claimWindowSecs);
        return effDispute < canonical ? effDispute : canonical;
    }

    /// @dev Fixed global settlement-open boundary `matchDeadline + 8 * claimWindowSecs`
    ///      (identical on both legs and never mutated by local `block.timestamp`).
    ///      Enforces `2 * matchSkew < claimWindowSecs <= matchMaxClaimWindow` using
    ///      the create-time snapshotted bounds (fallback to live config for
    ///      pre-upgrade matches) so neither leg can ever settle (`> D + 8*W`) while
    ///      the opposite leg can still accept mutations (`<= D + 7*W`), even under
    ///      max clock skew `S`, and the refundTimeout backstop
    ///      (`D + 8 * matchMaxClaimWindow + 2 * matchSkew`) strictly follows.
    function _claimWindowEnd(uint64 matchDeadline, uint32 claimWindowSecs, uint64 matchMaxClaimWindow, uint32 matchSkew)
        private
        pure
        returns (uint64)
    {
        if (uint256(claimWindowSecs) > uint256(matchMaxClaimWindow)) revert BadConfig();
        if (uint256(claimWindowSecs) <= 2 * uint256(matchSkew)) revert BadConfig();
        uint256 end256 = uint256(matchDeadline) + MAX_CLAIM_WINDOW_MULTIPLIER * uint256(claimWindowSecs);
        if (end256 > type(uint64).max) revert BadConfig();
        return uint64(end256);
    }

    /// @notice Replace the best claim with a strictly more complete checkpoint
    ///         (reveals supersede commits) under the unified 8-window global schedule:
    ///         - Inside `<= D + (stepCount + 1) * W`: any valid checkpoint is accepted
    ///           uncapped and clears `lateMirrorClaim[matchId] = false` (ISA-CHAIN-1),
    ///           so a prior lower-step late mirror cannot strip an honest winner's
    ///           timely `WinAll` while the opposite leg still has `W - S > S` to mirror.
    ///         - Past `D + (stepCount + 1) * W` (up to `_disputeCloseDeadline = D + 7 * W`):
    ///           - Branch A (F-01): `WinAll -> non-WinAll` downgrade is accepted up to
    ///             `D + 7 * W` so an opposite-leg terminal/timeout checkpoint can always
    ///             downgrade a stale `WinAll` claim and protect float solvency.
    ///           - Branch B: Late-mirror `LoseAll` supersede is capped at
    ///             `min(D + (stepCount + 2) * W, D + 6 * W)` and sets `lateMirrorClaim`.
    ///           - Branch C (F-03): Rebuttal on a `lateMirrorClaim` leg is accepted up
    ///             to `D + 6 * W` (leaving `[D + 6 * W, D + 7 * W]` for opposite-leg
    ///             downgrade, and capping any `WinAll` to `KeepStake`).
    ///           - Branch D: Any other late supersede reverts `DeadlinePassed()`.
    function supersedeClaim(
        CertLib.MatchLiveCert calldata cert,
        CertLib.Checkpoint calldata cp,
        bytes[2] calldata cpSigs
    ) external {
        Match storage m = matches[cert.matchId];
        if (m.status != Status.Claiming) revert InvalidStatus();
        if (cert.matchLiveDigest() != m.matchLiveDigest) revert CertMismatch();
        if (cp.matchLiveDigest != m.matchLiveDigest) revert CertMismatch();
        if (block.timestamp > _effectiveDisputeCloseDeadline(m, cert.claimWindowSecs)) revert DeadlinePassed();
        // An equivocation verdict (bestStepCount == max or localEquivocated) is
        // final and cannot be superseded by a completeness claim.
        if (localEquivocated[cert.matchId] || m.localEquivocated || m.bestStepCount == type(uint8).max) {
            revert BadOutcome();
        }
        if (cp.stepCount <= m.bestStepCount || cp.stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        _verifyCheckpoint(cert, cp, cpSigs);
        _verifyMatchupBinding(cp, cert.matchupCommitment);

        uint8 rawOutcome = CertLib.deriveClaimOutcome(cp);
        uint8 nextOutcome = rawOutcome;
        uint64 stepEnd = _stepClaimDeadline(m.matchDeadline, cert.claimWindowSecs, cp.stepCount);

        if (block.timestamp <= stepEnd) {
            // ISA-CHAIN-1: In-window step-k supersede is accepted uncapped and
            // clears `lateMirrorClaim` so an earlier lower-step late mirror
            // cannot poison an honest winner's timely `WinAll`, while keeping
            // `lateMirrorClaim[id] => bestOutcome != WinAll` intact.
            lateMirrorClaim[cert.matchId] = false;
        } else {
            Result prevResult = _classify(m.bestOutcomeKind, m.playerIsP1);
            Result rawResult = _classify(rawOutcome, m.playerIsP1);
            bool isWinAllDowngrade = (prevResult == Result.WinAll && rawResult != Result.WinAll);

            if (isWinAllDowngrade) {
                // Branch A (F-01 / N2): WinAll -> non-WinAll downgrade allowed up
                // to _effectiveDisputeCloseDeadline (already checked above).
            } else if (rawResult == Result.LoseAll) {
                // Branch B (N2): Late-mirror LoseAll supersede capped at
                // _effectiveLateMirrorOpenDeadline(m, W, cp.stepCount).
                if (block.timestamp > _effectiveLateMirrorOpenDeadline(m, cert.claimWindowSecs, cp.stepCount)) {
                    revert DeadlinePassed();
                }
                lateMirrorClaim[cert.matchId] = true;
            } else if (lateMirrorClaim[cert.matchId]) {
                // Branch C (F-03 / N2): Rebuttal on a late-mirrored leg allowed
                // up to _effectiveRebuttalCloseDeadline(m, W), capping WinAll -> KeepStake.
                if (block.timestamp > _effectiveRebuttalCloseDeadline(m, cert.claimWindowSecs)) {
                    revert DeadlinePassed();
                }
                nextOutcome = _capLateMirrorOutcome(cert.matchId, rawOutcome, m.playerIsP1);
            } else {
                // Branch D: No late supersede allowed.
                revert DeadlinePassed();
            }
        }

        m.bestStepCount = cp.stepCount;
        m.bestOutcomeKind = nextOutcome;
        emit ClaimSuperseded(cert.matchId, cp.stepCount, m.bestOutcomeKind);
    }

    /// @notice Two distinct co-signed checkpoints at the same stepCount
    ///         from the counterparty session key = counter-equivocation. Which party
    ///         equivocated is recorded as an explicit flag, so the verdict
    ///         is order-independent and never inferred from the current
    ///         claim outcome: local-only → local forfeits; counter-only →
    ///         local wins; both → both forfeit. Executable at most once per
    ///         match (`!m.counterEquivocated`) up to the fixed global
    ///         dispute-close deadline (`D + 7 * W`).
    function submitEquivocationProof(
        CertLib.MatchLiveCert calldata cert,
        CertLib.Checkpoint calldata cpA,
        CertLib.Checkpoint calldata cpB,
        bytes calldata sigA,
        bytes calldata sigB
    ) external {
        Match storage m = matches[cert.matchId];
        if (m.status != Status.Locked && m.status != Status.Claiming) revert InvalidStatus();
        if (m.counterEquivocated) revert InvalidStatus();

        // Bind the cert to this match and enforce the fixed global dispute-close
        // deadline (`D + 7 * W`) using the digest-pinned `cert.claimWindowSecs`.
        bytes32 liveDigest = cert.matchLiveDigest();
        if (cert.matchDeadline != m.matchDeadline) revert CertMismatch();
        // Unconditionally bind to the operator-signed cert digest snapshotted
        // at lockTranche (NEW-CRIT-01).
        if (m.matchLiveDigest != liveDigest) revert CertMismatch();
        if (block.timestamp > _effectiveDisputeCloseDeadline(m, cert.claimWindowSecs)) revert DeadlinePassed();
        if (cpA.matchLiveDigest != liveDigest || cpB.matchLiveDigest != liveDigest) {
            revert CertMismatch();
        }

        if (cpA.stepCount != cpB.stepCount || cpA.stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        bytes32 digestA = cpA.checkpointDigest();
        bytes32 digestB = cpB.checkpointDigest();
        if (digestA == digestB) revert BadOutcome();

        address signerA = VerifyLib.recoverSigner(digestA, sigA);
        address signerB = VerifyLib.recoverSigner(digestB, sigB);
        if (signerA != signerB || signerA != m.counterSessionKey) revert BadSignature();

        m.counterEquivocated = true;
        m.status = Status.Claiming;
        // Verdict from flags only — order-independent, never read from the
        // current claim outcome. ISA-CHAIN-1: do not cap under `lateMirrorClaim`
        // and clear the flag; `submitEquivocationProof` closes at
        // `_effectiveDisputeCloseDeadline` (`D + 7*W` / `claimWindowEnd - W`),
        // preserving a full `W - S > S` window for deadline-free
        // `proveLocalEquivocation` on the opposite leg before `settleClaim`.
        bool localEq = m.localEquivocated || localEquivocated[cert.matchId];
        uint8 eqOutcome = _equivocationOutcome(m.playerIsP1, localEq, m.counterEquivocated);
        lateMirrorClaim[cert.matchId] = false;
        m.bestOutcomeKind = eqOutcome;
        m.bestStepCount = type(uint8).max; // equivocation verdict is final
        emit EquivocationProven(cert.matchId, signerA, m.bestOutcomeKind);
    }

    /// @notice Prove that the LOCAL player's session key (`m.sessionKey`) signed
    ///         two distinct checkpoints at the same `(matchId, stepCount)`.
    ///         Records `localEquivocated[matchId] = true`, sets an un-supersedable
    ///         forfeiture verdict, allows immediate settlement via {settleClaim}
    ///         without waiting out `claimWindowEnd` when `!counterEquivocated`,
    ///         and blocks the equivocating local player from {openClaim},
    ///         {supersedeClaim}, non-`LoseAll` {settle}, and {refundTimeout}.
    function proveLocalEquivocation(
        bytes32 matchId,
        CertLib.Checkpoint calldata cpA,
        CertLib.Checkpoint calldata cpB,
        bytes calldata sigA,
        bytes calldata sigB
    ) external {
        Match storage m = matches[matchId];
        if (m.status != Status.Locked && m.status != Status.Claiming) revert InvalidStatus();
        if (m.localEquivocated || localEquivocated[matchId]) revert InvalidStatus();

        bytes32 liveDigest = m.matchLiveDigest;
        if (liveDigest == bytes32(0)) revert CertMismatch();
        if (cpA.matchLiveDigest != liveDigest || cpB.matchLiveDigest != liveDigest) {
            revert CertMismatch();
        }

        if (cpA.stepCount != cpB.stepCount || cpA.stepCount > CertLib.TERMINAL_STEP_COUNT) revert BadOutcome();
        bytes32 digestA = cpA.checkpointDigest();
        bytes32 digestB = cpB.checkpointDigest();
        if (digestA == digestB) revert BadOutcome();

        address signerA = VerifyLib.recoverSigner(digestA, sigA);
        address signerB = VerifyLib.recoverSigner(digestB, sigB);
        if (signerA != signerB || signerA != m.sessionKey) revert BadSignature();

        localEquivocated[matchId] = true;
        m.localEquivocated = true;
        m.status = Status.Claiming;
        m.bestOutcomeKind = _equivocationOutcome(m.playerIsP1, true, m.counterEquivocated);
        m.bestStepCount = type(uint8).max;
        emit LocalEquivocationProven(matchId, signerA, m.bestOutcomeKind);
        emit EquivocationProven(matchId, signerA, m.bestOutcomeKind);
    }

    /// @dev Deterministic equivocation verdict. local-only → local forfeits
    ///      (counterparty wins this leg); counter-only → local wins; both →
    ///      both forfeit.
    function _equivocationOutcome(bool localIsP1, bool localEq, bool counterEq) private pure returns (uint8) {
        if (localEq && counterEq) return CertLib.TIMEOUT_BOTH_FORFEIT;
        if (localEq) return localIsP1 ? CertLib.TIMEOUT_P2_WINS : CertLib.TIMEOUT_P1_WINS;
        return localIsP1 ? CertLib.TIMEOUT_P1_WINS : CertLib.TIMEOUT_P2_WINS;
    }

    /// @notice Execute the best claim after the window closes, or IMMEDIATELY
    ///         only when the local player alone has been proven to equivocate
    ///         (`localEquivocated && !counterEquivocated`, CRIT-1) so dual
    ///         equivocation cannot front-run an opposite-leg 3-of-3 OutcomeCert
    ///         and divert pool reimbursement into treasury/prize.
    function settleClaim(bytes32 matchId) external nonReentrant {
        Match storage m = matches[matchId];
        if (m.status != Status.Claiming) revert InvalidStatus();
        bool localEq = localEquivocated[matchId] || m.localEquivocated;
        bool immediateLocalForfeit = localEq && !m.counterEquivocated;
        if (!immediateLocalForfeit && block.timestamp <= m.claimWindowEnd) {
            revert DeadlineNotReached();
        }

        m.status = Status.ClaimSettled;
        (uint256 toPlayer,) = _execute(matchId, m, m.bestOutcomeKind);
        emit ClaimSettled(matchId, m.bestOutcomeKind, toPlayer);
    }

    // ---------------------------------------------------------------------
    // Refund paths — every non-happy path conserves value
    // ---------------------------------------------------------------------

    /// @notice Match never reached Locked: full stake back after the fund
    ///         deadline plus 2×skewMarginSecs (CRIT-2 cross-chain disjointness
    ///         with opposite-leg lock). Pool untouched.
    function refundNoCert(bytes32 matchId) external nonReentrant {
        Match storage m = matches[matchId];
        if (m.status != Status.Funded) revert InvalidStatus();
        uint32 matchSkew = matchSkewMarginSecs[matchId];
        if (matchSkew == 0) matchSkew = skewMarginSecs;
        if (block.timestamp <= uint256(m.fundDeadline) + 2 * uint256(matchSkew)) revert DeadlineNotReached();

        m.status = Status.RefundedNoCert;
        uint256 amount = m.stakeWei;
        emit Refunded(matchId, Status.RefundedNoCert, amount);
        _settle(m.player, amount);
    }

    /// @notice Backstop after the claim window plus 2×skewMargin (snapshotted at
    ///         lock as m.timeoutOpensAt). Two cases:
    ///         - Locked, no claim ever filed: player made whole, tranche back to
    ///           the pool — any unfiled forfeit is eaten by the operator by design.
    ///         - Claiming (without local equivocation): a co-signed claim already
    ///           proved the outcome, so this realizes THAT outcome exactly like
    ///           settleClaim. An equivocating local player is blocked from
    ///           refundTimeout ({settleClaim} executes the forfeiture instead).
    function refundTimeout(bytes32 matchId) external nonReentrant {
        Match storage m = matches[matchId];
        if (m.status != Status.Locked && m.status != Status.Claiming) revert InvalidStatus();
        if (localEquivocated[matchId] || m.localEquivocated) revert InvalidStatus();
        if (block.timestamp <= m.timeoutOpensAt) revert DeadlineNotReached();

        if (m.status == Status.Claiming) {
            m.status = Status.ClaimSettled;
            (uint256 toPlayer,) = _execute(matchId, m, m.bestOutcomeKind);
            emit ClaimSettled(matchId, m.bestOutcomeKind, toPlayer);
            return;
        }

        m.status = Status.RefundedTimeout;
        _clearPendingShortfall(matchId);
        _releaseTranche(m);
        uint256 amount = m.stakeWei;
        emit Refunded(matchId, Status.RefundedTimeout, amount);
        _settle(m.player, amount);
    }

    // ---------------------------------------------------------------------
    // Float pool
    // ---------------------------------------------------------------------

    /// @notice Fund operator float — restricted to owner or operatorSigner (P1-06).
    function poolDeposit() external payable {
        if (msg.sender != owner() && msg.sender != operatorSigner()) revert UnauthorizedPoolFunder();
        poolFree += msg.value;
        emit PoolDeposited(msg.sender, msg.value);
    }

    /// @notice Withdraw operator float — free balance only; locked tranches,
    ///         unsettled clamped match shortfalls (`totalPendingShortfallWei`),
    ///         and unpaid mirror-lock player shortfalls (`totalShortfallWei`)
    ///         are strictly senior and block `poolWithdraw` until cleared
    ///         (P0-06 / CHAIN-3).
    function poolWithdraw(uint256 amount) external onlyOwner nonReentrant {
        if (totalShortfallWei > 0 || totalPendingShortfallWei > 0) revert ShortfallOutstanding();
        if (amount > poolFree) revert PoolInsufficient();
        poolFree -= amount;
        emit PoolWithdrawn(amount);
        _pay(owner(), amount);
    }

    /// @notice Permissionlessly reimburse a winning player's recorded mirror-lock
    ///         shortfall from available `poolFree` liquidity (P0-06). Supports
    ///         partial claims when `poolFree < owed` so players never deadlock.
    function claimShortfall(address player) external nonReentrant {
        uint256 owed = shortfallOwed[player];
        if (owed == 0) revert NothingToWithdraw();
        if (poolFree == 0) revert PoolInsufficient();
        uint256 pay = poolFree < owed ? poolFree : owed;
        shortfallOwed[player] = owed - pay;
        totalShortfallWei -= pay;
        poolFree -= pay;
        emit ShortfallClaimed(player, pay);
        _settle(player, pay);
    }

    /// @notice Sweep the per-chain tournament pot (homogeneous forfeits) to
    ///         the prize-distribution flow.
    function withdrawPrizePool(address to, uint256 amount) external onlyOwner nonReentrant {
        if (to == address(0)) revert BadConfig();
        if (amount > prizePoolWei) revert PoolInsufficient();
        prizePoolWei -= amount;
        _pay(to, amount);
        emit PrizePoolWithdrawn(to, amount);
    }

    /// @notice Delegate exclusive mirror-lock privileges to a dedicated watchtower
    ///         address distinct from `operatorSigner()` and `treasury` (F-02).
    ///         Pass `address(0)` to revoke delegation (leaving `owner()` only).
    function setLockOperator(address lockOperator_) external onlyOwner {
        if (lockOperator_ != address(0) && (lockOperator_ == operatorSigner() || lockOperator_ == treasury)) {
            revert BadConfig();
        }
        lockOperator = lockOperator_;
        emit LockOperatorUpdated(lockOperator_);
    }

    function setConfig(
        address operatorSigner_,
        address treasury_,
        uint16 treasurySplitBps_,
        uint128 stakeWei_,
        uint128 maxTrancheWei_,
        uint128 dailyTrancheCapWei_,
        uint32 maxClaimWindowSecs_,
        uint32 skewMarginSecs_
    ) external onlyOwner {
        _validateConfig(
            owner(),
            operatorSigner_,
            treasury_,
            treasurySplitBps_,
            stakeWei_,
            maxTrancheWei_,
            dailyTrancheCapWei_,
            maxClaimWindowSecs_,
            skewMarginSecs_
        );
        // F-02: preserve key separation between lockOperator and operatorSigner/treasury.
        if (lockOperator != address(0) && (operatorSigner_ == lockOperator || treasury_ == lockOperator)) {
            revert BadConfig();
        }
        // N1 / A1 / A2: Per-match `matchOperatorSigner` and `matchMaxTrancheWei`
        // snapshots isolate all in-flight `Funded` and `Locked` matches from
        // config updates, so emergency `operatorSigner` rotation and
        // `maxTrancheWei` reductions succeed immediately without quiescence.
        _setAuthorizedSigner(operatorSigner_);
        treasury = treasury_;
        treasurySplitBps = treasurySplitBps_;
        stakeWei = stakeWei_;
        maxTrancheWei = maxTrancheWei_;
        dailyTrancheCapWei = dailyTrancheCapWei_;
        maxClaimWindowSecs = maxClaimWindowSecs_;
        skewMarginSecs = skewMarginSecs_;
        emit ConfigUpdated();
    }

    function pause() external onlyOwner {
        _pause();
    }

    function unpause() external onlyOwner {
        _unpause();
    }

    // ---------------------------------------------------------------------
    // Internals
    // ---------------------------------------------------------------------

    /// @dev Verify the match-live cert: our leg's terms against locally
    ///      recorded escrow state (existence ≠ agreement — review 01/03
    ///      finding U3), chain/contract domain binding, quote freshness,
    ///      and all three signatures.
    function _verifyMatchLive(Match storage m, CertLib.MatchLiveCert calldata cert, bytes[3] calldata sigs)
        private
        view
        returns (bytes32 liveDigest)
    {
        CertLib.Leg calldata leg = cert.legB; // leg B is ALWAYS the EVM leg
        bool trancheOk = mirrorLockClamped[cert.matchId] ? leg.tranche >= m.trancheWei : leg.tranche == m.trancheWei;
        if (
            leg.chainTag != chainTag || leg.contractId != _contractIdWord()
                || leg.player != bytes32(uint256(uint160(m.player))) || leg.sessionKey != m.sessionKey
                || cert.legA.sessionKey != m.counterSessionKey || leg.stake != m.stakeWei || !trancheOk
                || cert.matchDeadline != m.matchDeadline || cert.aIsP1 > 1 || (cert.aIsP1 == 1) == m.playerIsP1
        ) revert CertMismatch();
        liveDigest = cert.matchLiveDigest();
        // Quote freshness: the rate schedule must have been quoted no
        // earlier than maxAge before the tranche lock anchored the match,
        // except for the exact digest-pinned cert already accepted by an
        // operator mirror-lock during the exclusive grace window (W2-CRIT-1).
        if (liveDigest != m.matchLiveDigest && uint256(cert.quoteTimestamp) + cert.quoteMaxAgeSecs < m.lockedAt) {
            revert StaleQuote();
        }

        _requireSigner(liveDigest, sigs[0], cert.legA.sessionKey);
        _requireSigner(liveDigest, sigs[1], leg.sessionKey);
        _requireMatchOperatorSig(cert.matchId, liveDigest, sigs[2]);
    }

    function _verifyCheckpoint(
        CertLib.MatchLiveCert calldata cert,
        CertLib.Checkpoint calldata cp,
        bytes[2] calldata sigs
    ) private pure {
        bytes32 digest = cp.checkpointDigest();
        _requireSigner(digest, sigs[0], cert.legA.sessionKey);
        _requireSigner(digest, sigs[1], cert.legB.sessionKey);
    }

    /// @dev On a TERMINAL checkpoint the claim payoff reads `matchupType`. This
    ///      path has no operator signature over the outcome, so a colluding pair
    ///      could otherwise co-sign a fabricated `matchupType`. Bind it to the
    ///      matchmaker's commitment exactly as same-chain reveal does:
    ///      sha256(rMatchup) == matchupCommitment and matchupType == rMatchup LSB.
    ///      Non-terminal checkpoints derive timeout outcomes independent of it.
    function _verifyMatchupBinding(CertLib.Checkpoint calldata cp, bytes32 matchupCommitment) private pure {
        if (cp.stepCount != CertLib.TERMINAL_STEP_COUNT) return;
        if (sha256(abi.encodePacked(cp.rMatchup)) != matchupCommitment) revert CertMismatch();
        if (uint8(cp.rMatchup[31]) & 1 != cp.matchupType) revert CertMismatch();
    }

    function _requireSigner(bytes32 digest, bytes calldata sig, address expected) private pure {
        if (VerifyLib.recoverSigner(digest, sig) != expected) revert BadSignature();
    }

    /// @dev Operator-signature gate — the AttesterGated base holds the live key
    ///      (used by `createMatch` so rotating `operatorSigner` immediately blocks
    ///      any leaked key from creating new matches).
    function _requireOperatorSig(bytes32 digest, bytes calldata sig) private view {
        if (!_recoverAndCheck(digest, sig)) revert BadSignature();
    }

    /// @dev Resolve a match's snapshotted operator signer (slot 24), falling
    ///      back to live `operatorSigner()` for pre-upgrade matches.
    function _matchOperatorSigner(bytes32 matchId) private view returns (address) {
        address s = matchOperatorSigner[matchId];
        return s != address(0) ? s : operatorSigner();
    }

    /// @dev Resolve a match's snapshotted per-match tranche cap (slot 25),
    ///      falling back to live `maxTrancheWei` for pre-upgrade matches.
    function _matchMaxTrancheWei(bytes32 matchId) private view returns (uint128) {
        uint128 mt = matchMaxTrancheWei[matchId];
        return mt != 0 ? mt : maxTrancheWei;
    }

    /// @dev Match-scoped operator-signature gate (N1 / A2): verifies against the
    ///      signer snapshotted at `createMatch` so emergency rotation never
    ///      orphans in-flight `Funded` or `Locked` matches.
    function _requireMatchOperatorSig(bytes32 matchId, bytes32 digest, bytes calldata sig) private view {
        _requireSigner(digest, sig, _matchOperatorSigner(matchId));
    }

    /// @dev Split an amount into the treasury cut and its remainder. The
    ///      remainder (which absorbs the rounding dust) always goes to the
    ///      caller-chosen complementary bucket, so no wei is unaccounted.
    function _treasuryCut(uint256 amount) private view returns (uint256 cut, uint256 remainder) {
        cut = amount * treasurySplitBps / BPS_DENOM;
        remainder = amount - cut;
    }

    /// @dev Per-leg payoff routing — the EVM mirror of resolve_xleg.
    ///      Classifies the local player's result, then splits funds.
    ///      Conservation invariant (asserted before any transfer):
    ///        stake + tranche
    ///          == toPlayer + toTreasury + toPrize + toPoolReimburse + trancheReleased
    ///      i.e. every wei of escrowed stake and locked tranche is routed
    ///      exactly once.
    function _execute(bytes32 matchId, Match storage m, uint8 outcomeKind)
        private
        returns (uint256 toPlayer, uint256 toTreasury)
    {
        uint256 stake = m.stakeWei;
        uint256 tranche = m.trancheWei;

        uint256 toPrize = 0;
        uint256 toPoolReimburse = 0;
        uint256 trancheReleased = tranche; // released unless a win consumes it

        Result r = _classify(outcomeKind, m.playerIsP1);
        if (r == Result.WinAll) {
            // Winner takes own stake + the cross-chain counter-value of the
            // opponent's stake, paid from the locked tranche. NOTE: `tranche`
            // is operator-set (bounded by maxTrancheWei) and the cert only
            // proves the lock and the signed payout schedule agree on it —
            // cross-leg tranche==opponent-stake consistency is an operator
            // responsibility enforced off-chain via the co-signed rate
            // schedule, not an on-chain invariant. The float pool is the
            // loss-bearing party by design (decision.md §4.1).
            toPlayer = stake + tranche;
            trancheReleased = 0;
        } else if (r == Result.LoseAll) {
            // Full local forfeit: 100% of stake reimburses the operator pool
            // (whose opposite-leg float paid the winner), keeping WinAll +
            // LoseAll at 0-net float drift across both chains (matching
            // same-chain gain = 0 on winner-takes-all, P1-01).
            toTreasury = 0;
            toPoolReimburse = stake;
        } else if (r == Result.KeepStake) {
            toPlayer = stake;
        } else if (r == Result.HalfBack) {
            // Correct in the homogeneous matrix: half the local stake back,
            // the rest forfeits to treasury + local prize pool (same shape
            // as same-chain payoff.rs homogeneous resolution). The odd-stake
            // dust lands in `forfeit` and thence treasury/prize — conserved.
            toPlayer = stake / 2;
            (toTreasury, toPrize) = _treasuryCut(stake - toPlayer);
        } else {
            // ForfeitToTreasury: both-wrong / both-forfeit — whole local
            // stake splits treasury + local prize pool, pool untouched.
            (toTreasury, toPrize) = _treasuryCut(stake);
        }

        assert(stake + tranche == toPlayer + toTreasury + toPrize + toPoolReimburse + trancheReleased);

        // Effects: pool accounting before interactions (CEI).
        poolLocked -= tranche;
        poolFree += trancheReleased + toPoolReimburse;
        prizePoolWei += toPrize;

        uint128 pendingShortfall = _clearPendingShortfall(matchId);
        if (pendingShortfall > 0 && r == Result.WinAll) {
            shortfallOwed[m.player] += pendingShortfall;
            totalShortfallWei += pendingShortfall;
            emit ShortfallRecorded(matchId, m.player, pendingShortfall);
        }

        // Interactions last. The player is PUSH-PREFERRED via {_settle}: an EOA
        // wallet is paid inside this settling tx (matching the Solana xmatch leg,
        // which pushes lamports at settle), so a cross-chain winner who has left
        // the page still gets paid with no later {withdrawFor}. A reverting or
        // gas-heavy recipient falls back to the ledger, so it can never block
        // settlement or strand the released tranche (M1 preserved). Treasury
        // accrues via {_credit} and is swept by the DAO.
        if (toTreasury > 0) _credit(treasury, toTreasury);
        if (toPlayer > 0) _settle(m.player, toPlayer);
    }

    enum Result {
        WinAll, // own stake + opponent counter-value (from tranche)
        LoseAll, // full forfeit: 100% pool reimbursement
        KeepStake, // homogeneous both-correct
        HalfBack, // homogeneous, locally correct
        ForfeitToTreasury // both-wrong / both-forfeit: treasury + prize pool
    }

    /// @dev Map an outcome kind to the LOCAL player's result. Pure — the
    ///      seat (playerIsP1) is the only local context.
    function _classify(uint8 outcomeKind, bool localIsP1) private pure returns (Result) {
        if (outcomeKind == CertLib.HOMOG_BOTH_CORRECT) return Result.KeepStake;
        if (outcomeKind == CertLib.BOTH_WRONG || outcomeKind == CertLib.TIMEOUT_BOTH_FORFEIT) {
            return Result.ForfeitToTreasury;
        }
        if (outcomeKind == CertLib.HOMOG_P1_CORRECT) {
            return localIsP1 ? Result.HalfBack : Result.ForfeitToTreasury;
        }
        if (outcomeKind == CertLib.HOMOG_P2_CORRECT) {
            return localIsP1 ? Result.ForfeitToTreasury : Result.HalfBack;
        }
        // Heterogeneous + timeout winner-takes-all: local seat decides
        // whether this leg pays the winner or eats the forfeit.
        bool p1Wins = outcomeKind == CertLib.HETERO_P1_WINS || outcomeKind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = outcomeKind == CertLib.HETERO_P2_WINS || outcomeKind == CertLib.TIMEOUT_P2_WINS;
        if (!p1Wins && !p2Wins) revert BadOutcome();
        bool localWins = (p1Wins && localIsP1) || (p2Wins && !localIsP1);
        return localWins ? Result.WinAll : Result.LoseAll;
    }

    /// @dev Clear a clamped match's pending shortfall on termination and release
    ///      it from `totalPendingShortfallWei`. Saturating subtraction preserves
    ///      upgrade safety for any pre-upgrade clamped match created before
    ///      `totalPendingShortfallWei` (slot 21) existed.
    function _clearPendingShortfall(bytes32 matchId) private returns (uint128 pendingShortfall) {
        pendingShortfall = matchShortfallWei[matchId];
        if (pendingShortfall > 0) {
            matchShortfallWei[matchId] = 0;
            if (totalPendingShortfallWei >= pendingShortfall) {
                totalPendingShortfallWei -= pendingShortfall;
            } else {
                totalPendingShortfallWei = 0;
            }
        }
    }

    function _releaseTranche(Match storage m) private {
        uint256 tranche = m.trancheWei;
        if (tranche > 0) {
            poolLocked -= tranche;
            poolFree += tranche;
        }
    }

    function _pay(address to, uint256 amount) private {
        bool ok;
        assembly ("memory-safe") {
            ok := call(gas(), to, amount, 0, 0, 0, 0)
        }
        require(ok, "transfer failed");
    }

    // Pull-payment credit + withdraw() live in the shared PullPayment base.

    /// @notice Appended per-match local equivocation flag (preserves Match struct & slots 0..12).
    mapping(bytes32 => bool) public localEquivocated;

    /// @notice Deprecated UUPS slot 14 (formerly per-match extension guard; kept in
    ///         place so UUPS upgrades never shift slot 15 `lateMirrorClaim` or `__gap`).
    mapping(bytes32 => bool) public claimExtended;

    /// @notice Appended per-match flag set when `openClaim` or Branch B
    ///         `supersedeClaim` enters/updates `Claiming` inside a post-step
    ///         cross-leg mirror window (`LoseAll` only). Caps late-rebuttal
    ///         Branch C supersedes (`> stepEnd`) to `KeepStake`, and is cleared
    ///         on in-window supersedes (`<= stepEnd`) or counter-equivocation
    ///         proofs (`ISA-CHAIN-1`).
    mapping(bytes32 => bool) public lateMirrorClaim;

    /// @notice Appended per-match flag (slot 16) set when an `isOperator` mirror-lock
    ///         clamped `m.trancheWei` to `poolFree` (`< cert.legB.tranche`) so the leg
    ///         still transitions `Funded -> Locked` without violating pool solvency (`F-P0-02`).
    mapping(bytes32 => bool) public mirrorLockClamped;

    /// @notice Appended per-match snapshotted `skewMarginSecs` (slot 17) so live
    ///         `setConfig` never shifts in-flight `refundNoCert` or mirror windows (P1-06).
    mapping(bytes32 => uint32) public matchSkewMarginSecs;

    /// @notice Appended per-match clamped tranche shortfall (slot 18): `signedTranche - lockedTranche`.
    mapping(bytes32 => uint128) public matchShortfallWei;

    /// @notice Appended per-player unpaid mirror-lock shortfall owed after a clamped `WinAll` (slot 19).
    mapping(address => uint256) public shortfallOwed;

    /// @notice Appended aggregate unpaid player shortfall across all matches (slot 20);
    ///         blocks `poolWithdraw` while `> 0` (P0-06).
    uint256 public totalShortfallWei;

    /// @notice Appended aggregate unsettled mirror-lock shortfall across all
    ///         currently Locked/Claiming clamped matches (slot 21); blocks
    ///         `poolWithdraw` while `> 0` so float cannot exit before clamped
    ///         matches resolve (CHAIN-3).
    uint256 public totalPendingShortfallWei;

    /// @notice Appended per-match snapshotted `maxClaimWindowSecs` (slot 22) so
    ///         live `setConfig` cannot orphan already-funded matches or pull
    ///         `timeoutOpensAt` earlier before `lockTranche` lands (CHAIN-4).
    mapping(bytes32 => uint64) public matchMaxClaimWindowSecs;

    /// @notice Dedicated watchtower address authorized for exclusive mirror-locks
    ///         (slot 23, distinct from `operatorSigner()` and `treasury`, F-02).
    address public lockOperator;

    /// @notice Appended per-match snapshotted `operatorSigner` (slot 24) so
    ///         emergency signer rotation immediately blocks new matches without
    ///         orphaning in-flight `Funded` or `Locked` matches (N1 / A2).
    mapping(bytes32 => address) public matchOperatorSigner;

    /// @notice Appended per-match snapshotted `maxTrancheWei` (slot 25) so
    ///         reducing `maxTrancheWei` via `setConfig` never orphans in-flight
    ///         `Funded` matches (A1).
    mapping(bytes32 => uint128) public matchMaxTrancheWei;

    /// @dev Reserved storage gap for future UUPS upgrades (decremented 39 -> 37 for slots 24..25).
    uint256[37] private __gap;
}
