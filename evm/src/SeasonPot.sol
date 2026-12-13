// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

/// @title SeasonPot — seasons, per-player records, and merkle prize claims
/// @notice The EVM half of the tournament that Solana has had all along.
///
///         Solana splits forfeits into `Tournament.prize_lamports`, publishes a
///         merkle root at `finalize_tournament`, and lets players claim
///         permissionlessly with `claim_reward(amount, proof)`. It works and it
///         has real users — mainnet T1 finalized with 11 eligible players and
///         ~0.73 of 1.375 SOL was actually claimed.
///
///         EVM accrued the identical forfeit share into `prizePoolWei` and
///         offered NO claim path — only `withdrawPrizePool() onlyOwner`. EVM
///         players funded a pot they could never win. This closes that.
///
/// @dev Storage-only base for a UUPS proxy: no constructor, and a reserved gap
///      so the deriving game contract can add state without colliding on an
///      upgrade. Every mutating entry point is guarded by the deriving contract.
abstract contract SeasonPot {
    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    struct Season {
        uint64 startTime;
        /// Immutable once set, exactly like Solana's `Tournament.end_time`.
        /// A season MUST expire for a payout to become owed — an open-ended
        /// season makes distribution the owner's discretion rather than an
        /// obligation.
        uint64 endTime;
        bool finalized;
        /// Merkle root over keccak256(0x00 ‖ address ‖ uint256 amount) leaves.
        bytes32 root;
        /// Forfeits accrued to THIS season while it was open. A season can
        /// only ever promise what it actually took in.
        uint256 accruedWei;
        /// Total promised at finalize; can never exceed `accruedWei`.
        uint256 prizeWei;
        /// Falls as players claim. Solana's equivalent field does NOT decrement
        /// — mainnet T1 still reports 1.375 SOL while holding 0.643 — and that
        /// defect is deliberately not reproduced here.
        uint256 remainingWei;
    }

    struct PlayerRecord {
        uint64 wins;
        uint64 games;
        bool claimed;
    }

    // -----------------------------------------------------------------------
    // Storage
    // -----------------------------------------------------------------------

    /// Games a player must finish in a season before any entitlement.
    /// Mirrors `chain_core::game::MIN_GAMES_FOR_PAYOUT`.
    uint64 public constant MIN_GAMES_FOR_PAYOUT = 5;

    /// How long unclaimed prize money waits before the owner may sweep it.
    /// Mirrors Solana's `UNCLAIMED_GRACE_SECS`.
    uint64 public constant UNCLAIMED_GRACE_SECS = 90 days;

    /// The length a production season SHOULD use. One year: the 90-day default
    /// is what expired mainnet tournament 2 on 2026-08-06 and took the Solana
    /// game down for 31 hours, because `endTime` cannot be extended.
    uint64 public constant DEFAULT_SEASON_DURATION_SECS = 365 days;

    /// Bounds on a season window. The duration is a PARAMETER, not a constant,
    /// mirroring Solana's `create_tournament(tournament_id, start_time,
    /// end_time)` which has always taken its window as arguments.
    ///
    /// Hardcoding a year made the contract untestable on a real chain: a live
    /// testnet cannot fast-forward, so `play -> expire -> finalize -> claim`
    /// could not be exercised anywhere except a forge `vm.warp`. A short season
    /// on testnet and a year on mainnet is the whole point.
    uint64 public constant MIN_SEASON_DURATION_SECS = 5 minutes;
    uint64 public constant MAX_SEASON_DURATION_SECS = 5 * 365 days;

    mapping(uint256 => Season) public seasons;
    mapping(uint256 => mapping(address => PlayerRecord)) public records;
    /// The season new games are attributed to.
    uint256 public currentSeasonId;
    /// Timestamp when each season was finalized (`_finalizeSeason`). Anchors
    /// `UNCLAIMED_GRACE_SECS` so delayed finalization never shortens players'
    /// claim window (LOW-05). Consumes 1 slot from `__gapSeasonPot` (slot 7 in
    /// `CoordinationGameV4`; mapping slots remain 0, keeping downstream slots intact).
    mapping(uint256 => uint64) public seasonFinalizedAt;

    /// Reserved so the deriving contract can grow without colliding on upgrade.
    uint256[44] private __gapSeasonPot;

    // -----------------------------------------------------------------------
    // Events / errors
    // -----------------------------------------------------------------------

    event SeasonStarted(uint256 indexed seasonId, uint64 startTime, uint64 endTime);
    event SeasonFinalized(uint256 indexed seasonId, bytes32 root, uint256 prizeWei);
    event PrizeClaimed(uint256 indexed seasonId, address indexed player, uint256 amount);
    event UnclaimedSwept(uint256 indexed seasonId, address indexed to, uint256 amount);

    error SeasonExists();
    error SeasonMissing();
    error SeasonStillOpen();
    error SeasonAlreadyFinalized();
    error SeasonNotFinalized();
    error PromiseExceedsBalance();
    error AlreadyClaimed();
    error BelowMinimumGames();
    error BadProof();
    error NothingToClaim();
    error GraceNotElapsed();
    error BadSeasonDuration();
    error BadSeasonId();

    // -----------------------------------------------------------------------
    // Season lifecycle
    // -----------------------------------------------------------------------

    /// @dev Startable while the current season is still running. Solana's
    ///      rollover hazard is not the expiry itself — it is having no NEXT
    ///      season ready when the current one ends, which is precisely what
    ///      broke mainnet on 2026-08-06.
    function _startSeason(uint256 seasonId, uint64 durationSecs) internal {
        if (seasonId == 0) revert BadSeasonId();
        if (seasons[seasonId].startTime != 0) revert SeasonExists();
        if (durationSecs < MIN_SEASON_DURATION_SECS || durationSecs > MAX_SEASON_DURATION_SECS) {
            revert BadSeasonDuration();
        }
        // forge-lint: disable-next-line(unsafe-typecast)
        // uint64 seconds overflows in year ~584 billion.
        uint64 nowTs = uint64(block.timestamp);
        uint64 end = nowTs + durationSecs;
        seasons[seasonId] = Season({
            startTime: nowTs, endTime: end, finalized: false, root: 0, accruedWei: 0, prizeWei: 0, remainingWei: 0
        });
        currentSeasonId = seasonId;
        emit SeasonStarted(seasonId, nowTs, end);
    }

    /// @dev Requires the season to have ENDED, mirroring
    ///      `finalize_tournament`'s `now > end_time`. `totalWei` is checked
    ///      against what is actually unowed, so a season can never promise more
    ///      than the contract holds.
    /// @dev Credit a resolved game's tournament share to the OPEN season.
    ///      This replaces v3's single `prizePoolWei`, which was owner-drainable
    ///      and had no claim path at all.
    function _accrue(uint256 amount) internal {
        _accrueTo(currentSeasonId, amount);
    }

    function _accrueTo(uint256 seasonId, uint256 amount) internal {
        if (amount == 0) return;
        seasons[seasonId].accruedWei += amount;
    }

    function _finalizeSeason(uint256 seasonId, bytes32 root, uint256 totalWei) internal {
        Season storage s = seasons[seasonId];
        if (s.startTime == 0) revert SeasonMissing();
        if (s.finalized) revert SeasonAlreadyFinalized();
        // forge-lint: disable-next-line(block-timestamp)
        // Season windows are YEAR-scale; miner timestamp drift of seconds
        // cannot change whether a season has ended. Mirrors Solana's
        // `finalize_tournament` requiring `now > end_time`.
        if (block.timestamp <= s.endTime) revert SeasonStillOpen();
        // A season may only promise what IT accrued. Bounding on the contract
        // balance instead would let one season promise another's money, or
        // money already owed to unclaimed players elsewhere.
        if (totalWei > s.accruedWei) revert PromiseExceedsBalance();

        s.finalized = true;
        s.root = root;
        s.prizeWei = totalWei;
        s.remainingWei = totalWei;
        // forge-lint: disable-next-line(unsafe-typecast)
        seasonFinalizedAt[seasonId] = uint64(block.timestamp);
        emit SeasonFinalized(seasonId, root, totalWei);
    }

    // -----------------------------------------------------------------------
    // Player record
    // -----------------------------------------------------------------------

    /// @dev Called on every resolution. `p1Won`/`p2Won` come from the shared
    ///      core's `outcome_to_wins` and are NOT derivable from the amounts:
    ///      HOMOG_BOTH_CORRECT returns each player's own stake (zero net gain)
    ///      and yet awards BOTH a win, because a win records a correct read of
    ///      the opponent rather than a profit.
    function _recordResult(address p1, address p2, bool p1Won, bool p2Won) internal {
        _recordResultFor(currentSeasonId, p1, p2, p1Won, p2Won);
    }

    function _recordResultFor(uint256 seasonId, address p1, address p2, bool p1Won, bool p2Won) internal {
        PlayerRecord storage r1 = records[seasonId][p1];
        PlayerRecord storage r2 = records[seasonId][p2];
        unchecked {
            // u64 games cannot realistically overflow; the pot is bounded by
            // the contract balance long before this does.
            r1.games += 1;
            r2.games += 1;
            if (p1Won) r1.wins += 1;
            if (p2Won) r2.wins += 1;
        }
    }

    // -----------------------------------------------------------------------
    // Claim
    // -----------------------------------------------------------------------

    /// @dev Leaf and node hashing mirror `claim_reward.rs` exactly:
    ///        leaf     = keccak256(0x00 ‖ addr ‖ amount)
    ///        internal = keccak256(0x01 ‖ min ‖ max)
    ///      Domain separation blocks second-preimage attacks; sorted children
    ///      make proofs order-independent, which is what OpenZeppelin's
    ///      `processProof` does natively — so the two agree by construction.
    ///
    ///      Returns the amount owed; the caller performs the transfer so this
    ///      base stays free of value movement (CEI is the caller's to enforce).
    function _claim(uint256 seasonId, address player, uint256 amount, bytes32[] calldata proof)
        internal
        returns (uint256)
    {
        Season storage s = seasons[seasonId];
        if (!s.finalized) revert SeasonNotFinalized();
        if (amount == 0) revert NothingToClaim();

        PlayerRecord storage rec = records[seasonId][player];
        if (rec.claimed) revert AlreadyClaimed();
        if (rec.games < MIN_GAMES_FOR_PAYOUT) revert BelowMinimumGames();

        if (proof.length > MAX_PROOF_LEN) revert BadProof();
        bytes32 leaf = leafFor(player, amount);
        if (_verifyProof(leaf, proof, s.root) == false) revert BadProof();

        // Effects before the caller's interaction.
        rec.claimed = true;
        if (amount > s.remainingWei) revert PromiseExceedsBalance();
        s.remainingWei -= amount;

        emit PrizeClaimed(seasonId, player, amount);
        return amount;
    }

    /// @dev Only after the grace window following finalization. Sweeps unclaimed
    ///      player prizes plus any unallocated surplus (accruedWei - prizeWei),
    ///      preventing fund stranding while ensuring delayed finalization never
    ///      truncates players' 90-day claim window (LOW-05).
    function _sweepUnclaimed(uint256 seasonId) internal returns (uint256) {
        Season storage s = seasons[seasonId];
        if (!s.finalized) revert SeasonNotFinalized();
        uint64 graceAnchor = seasonFinalizedAt[seasonId];
        if (graceAnchor == 0) graceAnchor = s.endTime;
        // forge-lint: disable-next-line(block-timestamp)
        // 90-day grace; seconds of drift are immaterial.
        if (block.timestamp <= uint256(graceAnchor) + UNCLAIMED_GRACE_SECS) revert GraceNotElapsed();
        uint256 unallocated = s.accruedWei > s.prizeWei ? s.accruedWei - s.prizeWei : 0;
        uint256 amount = s.remainingWei + unallocated;
        if (amount == 0) revert NothingToClaim();
        s.remainingWei = 0;
        s.accruedWei = s.prizeWei;
        return amount;
    }

    /// Maximum proof depth — mirrors `claim_reward.rs`'s MAX_PROOF_LEN (2^20
    /// leaves). Bounds gas and matches the Solana bound exactly.
    uint256 internal constant MAX_PROOF_LEN = 20;

    /// @dev Walks the proof with SOLANA's node format, deliberately NOT
    ///      OpenZeppelin's.
    ///
    ///      OZ `MerkleProof.verify` hashes sorted pairs as
    ///      `keccak256(min ‖ max)` with NO domain-separation byte.
    ///      `claim_reward.rs` uses `keccak256(0x01 ‖ min ‖ max)`. Those are
    ///      DIFFERENT trees. Using the library here would silently reject every
    ///      proof produced by the Solana-format finalizer — caught by
    ///      `SeasonPot.t.sol`, which builds its root the Solana way.
    ///
    ///      One format, both chains: that is the whole point of the shared core.
    function _verifyProof(bytes32 leaf, bytes32[] calldata proof, bytes32 root) internal pure returns (bool) {
        bytes32 current = leaf;
        for (uint256 i = 0; i < proof.length; i++) {
            bytes32 sib = proof[i];
            (bytes32 lo, bytes32 hi) = current <= sib ? (current, sib) : (sib, current);
            current = keccak256(abi.encodePacked(bytes1(0x01), lo, hi));
        }
        return current == root;
    }

    /// @notice The merkle leaf for a given entitlement — exposed so the
    ///         off-chain finalizer can be checked against the chain rather than
    ///         trusted to agree with it.
    function leafFor(address player, uint256 amount) public pure returns (bytes32) {
        return keccak256(abi.encodePacked(bytes1(0x00), player, amount));
    }
}
