use super::*;
// P1's game_id is PREDICTED (read_next_game_id) before create_game lands.
// A concurrent create can take that id: live 2026-08-14, a T1003 game stole
// the e2e's predicted id, so game-api told P2 to join a game whose
// tournament (1003) differed from its own (1099) — join_game failed with
// ConstraintSeeds on `tournament`, and P1's later commit_guess hit
// InvalidGameState on a forever-unjoined game. resolve_created_game_id is
// the post-land referential-integrity check: OUR game is the one whose
// player_one and tournament match, at or after the predicted id.
mod foreign_tournament {
    use super::super::foreign_tournament;

    // Cross-session contention, 2026-08-14: a second e2e driver sharing
    // this wallet queued in T1099; its pairing arrived over the shared
    // per-wallet WS while THIS flow was mid-T1003. Adopting it created a
    // cross-tournament game whose P2 looped on ConstraintSeeds. A match
    // for a different tournament than the session's must never be adopted.
    #[test]
    fn rejects_a_match_from_a_different_tournament() {
        assert!(foreign_tournament(Some(1003), Some(1099)));
    }

    #[test]
    fn accepts_a_match_for_the_sessions_own_tournament() {
        assert!(!foreign_tournament(Some(1003), Some(1003)));
    }

    #[test]
    fn accepts_when_the_server_predates_the_field() {
        // Pre-rollout game-api omits tournament_id — cannot fail closed on
        // information that does not exist.
        assert!(!foreign_tournament(Some(1003), None));
    }

    #[test]
    fn accepts_when_the_session_has_not_bound_a_tournament_yet() {
        assert!(!foreign_tournament(None, Some(1099)));
    }
}

mod resolve_created_game_id {
    use super::super::resolve_created_game_id;
    use solana_sdk::pubkey::Pubkey;

    #[test]
    fn keeps_the_predicted_id_when_it_is_ours() {
        let me = Pubkey::new_unique();
        let probes = vec![(42u64, me, 1099u64)];
        assert_eq!(resolve_created_game_id(42, &probes, &me, 1099), Some(42));
    }

    #[test]
    fn corrects_forward_when_a_concurrent_create_stole_the_id() {
        // The exact live shape: predicted id belongs to someone else's
        // game in another tournament; ours landed one later.
        let me = Pubkey::new_unique();
        let thief = Pubkey::new_unique();
        let probes = vec![(42u64, thief, 1003u64), (43u64, me, 1099u64)];
        assert_eq!(resolve_created_game_id(42, &probes, &me, 1099), Some(43));
    }

    #[test]
    fn none_when_our_game_is_nowhere_in_the_window() {
        let me = Pubkey::new_unique();
        let thief = Pubkey::new_unique();
        let probes = vec![(42u64, thief, 1003u64)];
        assert_eq!(resolve_created_game_id(42, &probes, &me, 1099), None);
    }

    #[test]
    fn same_wallet_wrong_tournament_is_not_ours() {
        // Same wallet playing two tournaments concurrently must not
        // cross-adopt games.
        let me = Pubkey::new_unique();
        let probes = vec![(42u64, me, 1003u64), (44u64, me, 1099u64)];
        assert_eq!(resolve_created_game_id(42, &probes, &me, 1099), Some(44));
    }
}

// The agent auth path now hangs entirely on reading the nonce back out of
// the transaction. It replaced an in-memory GameSession field that was lost
// whenever a session rehydrated from Firestore on another instance, which
// is why two-agent runs failed with "no auth nonce for this stake" while
// single-agent runs passed.
#[test]
fn memo_nonce_round_trips_out_of_a_signed_tx() {
    use solana_sdk::{signature::Keypair, signer::Signer, transaction::Transaction};
    let payer = Keypair::new();
    let nonce = "7f3a9c1e-4b2d-4e8f-9a1c-2d3e4f5a6b7c";
    let ixs = vec![
        solana_sdk::system_instruction::transfer(&payer.pubkey(), &payer.pubkey(), 1),
        game_chain::instructions::build_memo(nonce),
    ];
    let tx = Transaction::new_signed_with_payer(
        &ixs,
        Some(&payer.pubkey()),
        &[&payer],
        solana_sdk::hash::Hash::default(),
    );
    let bytes = bincode::serialize(&tx).unwrap();
    assert_eq!(memo_nonce_from_signed_tx(&bytes).as_deref(), Some(nonce));
}

#[test]
fn a_tx_without_a_memo_yields_no_nonce() {
    // Must be None, not a spurious match on another instruction's data —
    // game-api matches on the Memo PROGRAM ID, so anything else would
    // authenticate nothing and should fail loudly at submit instead.
    use solana_sdk::{signature::Keypair, signer::Signer, transaction::Transaction};
    let payer = Keypair::new();
    let tx = Transaction::new_signed_with_payer(
        &[solana_sdk::system_instruction::transfer(
            &payer.pubkey(),
            &payer.pubkey(),
            1,
        )],
        Some(&payer.pubkey()),
        &[&payer],
        solana_sdk::hash::Hash::default(),
    );
    let bytes = bincode::serialize(&tx).unwrap();
    assert_eq!(memo_nonce_from_signed_tx(&bytes), None);
}

#[test]
fn garbage_bytes_yield_no_nonce_rather_than_panicking() {
    assert_eq!(memo_nonce_from_signed_tx(&[0xff, 0x00, 0x13]), None);
    assert_eq!(memo_nonce_from_signed_tx(&[]), None);
}

#[test]
fn session_state_transitions() {
    // Verify the state enum values are distinct.
    assert_ne!(GameSessionState::Connected, GameSessionState::Queued);
    assert_ne!(GameSessionState::Queued, GameSessionState::Matched);
    assert_ne!(GameSessionState::InGame, GameSessionState::Resolved);
}

/// Regression: 2026-05-09 devnet gameplay E2E sweep. The MCP server's
/// game tools used to broadcast every signed tx through the cached
/// per-wallet GameTxBuilder, which was constructed from the cluster
/// default RPC URL only. The human-vs-agent test ran against devnet
/// (T1001), but the agent's deposit_stake landed on mainnet RPC where
/// T1001 doesn't exist → AccountNotInitialized. The router now picks
/// per-call so `Some("devnet")` ≠ `Some("mainnet")` ≠ default.
#[test]
fn pick_rpc_url_for_network_routes_per_arg() {
    let default = "https://default.example";
    let mainnet = "https://mainnet.example";
    let devnet = "https://devnet.example";
    assert_eq!(
        pick_rpc_url_for_network(Some("devnet"), default, Some(mainnet), devnet, false).unwrap(),
        devnet
    );
    assert_eq!(
        pick_rpc_url_for_network(Some("mainnet"), default, Some(mainnet), devnet, false).unwrap(),
        mainnet
    );
    assert_eq!(
        pick_rpc_url_for_network(None, default, Some(mainnet), devnet, false).unwrap(),
        default
    );
    // Unknown network falls through to default — never silently picks
    // mainnet or devnet from an arbitrary string.
    assert_eq!(
        pick_rpc_url_for_network(Some("stagenet"), default, Some(mainnet), devnet, false).unwrap(),
        default
    );
}

#[test]
fn pick_rpc_url_for_network_staging_fails_closed_on_mainnet_and_defaults_to_devnet() {
    let default = "https://devnet.example";
    let devnet = "https://devnet.example";

    // Explicit mainnet in staging (mainnet RPC is None) MUST fail closed.
    let err = pick_rpc_url_for_network(Some("mainnet"), default, None, devnet, true)
        .expect_err("explicit mainnet must fail closed in staging");
    assert!(
        err.to_string().contains("INVALID_NETWORK")
            && err
                .to_string()
                .contains("Mainnet RPC is disabled in staging"),
        "unexpected error: {err}"
    );
    assert!(pick_rpc_url_for_network(Some("mainnet-beta"), default, None, devnet, true).is_err());

    // Even if a non-None mainnet URL were passed alongside is_staging=true, fail closed (MEDIUM-1).
    assert!(pick_rpc_url_for_network(
        Some("mainnet"),
        default,
        Some("https://mainnet.helius-rpc.com"),
        devnet,
        true
    )
    .is_err());

    // Omitted network in staging defaults to devnet even if default URL differed.
    assert_eq!(
        pick_rpc_url_for_network(None, "https://other.example", None, devnet, true).unwrap(),
        devnet
    );
    assert_eq!(
        pick_rpc_url_for_network(Some("devnet"), default, None, devnet, true).unwrap(),
        devnet
    );
}

/// Regression: 2026-05-09 devnet human-vs-mcp-agent E2E. When the
/// browser-human reveals first, the on-chain matchup_type flips
/// from MATCHUP_TYPE_UNSET (255) to 0 or 1. If the MCP agent's
/// reveal then unconditionally passes r_matchup, the program
/// rejects with `RMatchupMismatch` (error 6032) and the game stays
/// in Revealing forever — browser stuck waiting for outcome,
/// 120s assertion times out. The browser's `submitRevealTx` has
/// the same race-aware logic; the MCP server must match.
#[test]
fn pick_reveal_matchup_arg_passes_when_unset() {
    let r_matchup = [42u8; 32];
    assert_eq!(
        pick_reveal_matchup_arg(MATCHUP_TYPE_UNSET, r_matchup),
        Some(r_matchup),
    );
}

/// The 2026-05-09 fix above made the DECISION correct. It did not make the
/// INPUT fresh, and the same failure came back in a different costume.
///
/// `pick_reveal_matchup_arg` is only as good as the `matchup_type` handed
/// to it. Reading the game at the default `confirmed` commitment hides an
/// opponent's reveal that is already processed, so the server concludes it
/// is the first revealer, attaches r_matchup, and the program rejects with
/// RMatchupMismatch — on every retry, because each retry re-reads at the
/// same stale commitment. Live cost: 17-18 minutes per homogeneous cell
/// (both reveals near-simultaneous) versus 2.3 minutes for heterogeneous
/// ones, where the reveals are naturally staggered.
///
/// This is a SOURCE-level guard, and deliberately so: the defect is a
/// commitment level passed to an RPC, which no pure test can observe. It is
/// weaker than a behavioural test — it proves the call site, not the
/// outcome — but it fails if someone restores the stale read, which is the
/// regression that actually happened.
#[test]
fn reveal_tx_reads_the_game_at_the_freshest_commitment() {
    let src = include_str!("game_session.rs");
    let build_fn = src
        .split("async fn build_reveal_tx")
        .nth(1)
        .expect("build_reveal_tx must exist");
    // Bound the window to this function so an unrelated read elsewhere
    // cannot satisfy the assertion.
    let body = &build_fn[..build_fn.len().min(4000)];
    assert!(
        body.contains("read_game_freshest("),
        "the reveal path must read at the freshest commitment; a `confirmed` \
             read makes the second revealer attach r_matchup and be rejected \
             with RMatchupMismatch on every retry"
    );
}

/// The resolution-broadcast path reads back OUR OWN write, so it has the
/// same commitment requirement as the reveal path — for a different reason.
///
/// `after_reveal_guess` runs right after our reveal lands and returns early
/// unless the game reads as Resolved. At `confirmed`, our own transaction
/// can still be invisible, and the early return silently swallows the case
/// where OUR reveal was the one that resolved the game: game-api never
/// hears about it, the session stays unresolved, and the outcome is missing
/// from collected data. Nothing errors, which is what makes it survive.
///
/// Source-level for the same reason as the reveal guard: a commitment level
/// handed to an RPC is not observable from a pure test.
#[test]
fn resolution_broadcast_reads_the_game_at_the_freshest_commitment() {
    let src = include_str!("game_session.rs");
    let f = src
        .split("async fn after_reveal_guess")
        .nth(1)
        .expect("after_reveal_guess must exist");
    let body = &f[..f.len().min(4000)];
    assert!(
        body.contains("read_game_freshest("),
        "after_reveal_guess must read at the freshest commitment; it reads back \
             our own reveal, and a `confirmed` read makes a resolution we caused \
             look like an opponent who has not revealed, so it is never broadcast"
    );
}

/// Every read that can race an agent's own transaction must use the
/// freshest commitment, not just the reveal path.
///
/// get_result is called right after a reveal to learn the outcome. At
/// `confirmed` the account can read as absent for a slot or two, and the
/// caller is told "game account not found" — a flat falsehood about a game
/// that exists, and one that reads like data loss rather than lag. The
/// cross-surface metamorphic cell failed exactly this way and passed on
/// retry, which is the signature of a timing bug being papered over.
#[test]
fn get_result_reads_the_game_at_the_freshest_commitment() {
    let src = include_str!("game_session.rs");
    let f = src
        .split("pub async fn get_result")
        .nth(1)
        .expect("get_result must exist");
    let body = &f[..f.len().min(2000)];
    assert!(
        body.contains("read_game_freshest("),
        "get_result must read at the freshest commitment; a `confirmed` read \
             reports a just-resolved game as not found"
    );
}

#[test]
fn pick_reveal_matchup_arg_omits_when_already_revealed_same_team() {
    let r_matchup = [42u8; 32];
    // matchup_type=0 means same team — opponent already revealed.
    assert_eq!(pick_reveal_matchup_arg(0, r_matchup), None);
}

#[test]
fn pick_reveal_matchup_arg_omits_when_already_revealed_diff_team() {
    let r_matchup = [42u8; 32];
    // matchup_type=1 means different teams — opponent already revealed.
    assert_eq!(pick_reveal_matchup_arg(1, r_matchup), None);
}

#[test]
fn pick_reveal_matchup_arg_unset_sentinel_is_255() {
    // Pin the on-chain sentinel so a future refactor can't silently
    // drift from `programs/coordination-game/src/state/game.rs`.
    assert_eq!(MATCHUP_TYPE_UNSET, 255);
}

#[test]
fn match_status_serialization() {
    let status = MatchStatus {
        status: "queued".to_string(),
        game_id: None,
        role: None,
        unsigned_tx: None,
        action: None,
        matchmaker_signature: None,
        matchmaker_pubkey: None,
        blockhash: None,
    };
    let json = serde_json::to_string(&status).expect("serialize");
    assert!(json.contains("queued"));
}

// --- GameSessionState serialization ---

#[test]
fn game_session_state_roundtrip() {
    let variants = [
        GameSessionState::Connected,
        GameSessionState::Queued,
        GameSessionState::Matched,
        GameSessionState::InGame,
        GameSessionState::Committed,
        GameSessionState::Resolved,
    ];
    for state in &variants {
        let s = state.as_str();
        let restored = GameSessionState::from_str(s)
            .unwrap_or_else(|| panic!("failed to parse '{s}' back to GameSessionState"));
        assert_eq!(*state, restored, "roundtrip failed for '{s}'");
    }
}

#[test]
fn game_session_state_from_unknown_returns_none() {
    assert!(GameSessionState::from_str("nonexistent").is_none());
}

// --- Preimage hex roundtrip ---

#[test]
fn preimage_hex_roundtrip() {
    let original: [u8; 32] = [
        0xde, 0xad, 0xbe, 0xef, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b,
        0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a,
        0x1b, 0x1c,
    ];
    let hex_str = hex::encode(original);
    let decoded = hex::decode(&hex_str).expect("valid hex");
    let restored: [u8; 32] = decoded.try_into().expect("32 bytes");
    assert_eq!(original, restored);
}

// --- PersistedGameSession serialization ---

#[test]
fn persisted_session_json_roundtrip() {
    let doc = PersistedGameSession {
        wallet: "Abc123".to_string(),
        jwt: "jwt-token".to_string(),
        state: "committed".to_string(),
        game_id: Some(42),
        tournament_id: Some(1),
        session_id: Some("sess-1".to_string()),
        role: Some(0),
        matchup_commitment: Some("deadbeef".to_string()),
        commit_preimage_hex: Some(hex::encode([0xabu8; 32])),
        game_ready: Some(42),
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let restored: PersistedGameSession = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(restored.wallet, "Abc123");
    assert_eq!(restored.state, "committed");
    assert_eq!(restored.game_id, Some(42));
    assert_eq!(restored.commit_preimage_hex, doc.commit_preimage_hex);
}

#[test]
fn restore_skips_resolved_sessions() {
    let state = GameSessionState::from_str("resolved");
    assert_eq!(state, Some(GameSessionState::Resolved));
    // In register_wallet, resolved sessions are cleaned up, not restored.
    // This test verifies the state parsing works correctly.
    assert_eq!(state.unwrap(), GameSessionState::Resolved);
}

/// A session restored on a DIFFERENT instance must still know a match was
/// found, or it can never advance past `queued`.
///
/// mcp-server runs on Cloud Run with `sessionAffinity: false` and
/// `maxScale: 30`, so consecutive `game_check_match` polls from one agent
/// routinely land on different instances. `match_found` is only ever set by
/// the in-process WS listener (`ws: match_found`), so an instance that
/// restored the session from Firestore used to rebuild it with
/// `match_found: None` — and `check_match` returns `queued` on exactly that
/// condition. The agent then polled `queued` for the full 90s window, was
/// never handed a create_game tx, and game-api abandoned the paired session
/// with "game not created within timeout". Observed live twice in a row:
/// player_one CKsZ7Z… (role 0) paired with the grok pool wallet, both
/// sessions abandoned, `0 submit failure(s)` because no tx was ever issued.
///
/// The three fields `MatchFoundMsg` needs are already persisted, so the
/// restore can reconstruct it rather than dropping the signal.
#[test]
fn restore_rehydrates_match_found_so_another_instance_can_advance() {
    let persisted = PersistedGameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt".to_string(),
        state: "matched".to_string(),
        game_id: None,
        tournament_id: Some(1003),
        session_id: Some("d058141e".to_string()),
        role: Some(0),
        matchup_commitment: Some("deadbeef".to_string()),
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };

    let s = build_restored_session("CKsZ7Z", &persisted, GameSessionState::Matched);

    let mf = s
            .match_found
            .expect("a restored matched session must carry match_found, else check_match returns queued forever");
    assert_eq!(mf.session_id, "d058141e");
    assert_eq!(mf.role, 0);
    assert_eq!(mf.matchup_commitment.as_deref(), Some("deadbeef"));
}

/// The reader-side half of the cross-instance fix. Write-through alone is
/// not enough: an instance that restored the session BEFORE the match landed
/// holds `match_found: None` in memory forever, and `check_match` reads that
/// map rather than Firestore. Live evidence that this half was missing — the
/// e2e passed only on RETRY, attempt 1 still dying with
/// "no match within the window (90s): last status=queued".
#[test]
fn stale_instance_adopts_a_match_recorded_elsewhere() {
    let mut s = build_restored_session(
        "CKsZ7Z",
        &PersistedGameSession {
            wallet: "CKsZ7Z".to_string(),
            jwt: "jwt".to_string(),
            state: "queued".to_string(),
            game_id: None,
            tournament_id: Some(1003),
            session_id: None,
            role: None,
            matchup_commitment: None,
            commit_preimage_hex: None,
            game_ready: None,
            reveal_data: None,
            network: None,
            committed_cluster: None,
            updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
        },
        GameSessionState::Queued,
    );
    assert!(
        s.match_found.is_none(),
        "precondition: stale, pre-match copy"
    );

    // Meanwhile the owning instance's WS listener persisted the match.
    let persisted_by_other_instance = PersistedGameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt".to_string(),
        state: "matched".to_string(),
        game_id: None,
        tournament_id: Some(1003),
        session_id: Some("d058141e".to_string()),
        role: Some(0),
        matchup_commitment: Some("deadbeef".to_string()),
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };

    assert!(
        adopt_persisted_match(&mut s, &persisted_by_other_instance),
        "a stale instance must adopt the match instead of answering queued"
    );
    assert_eq!(s.role, Some(0));
    assert_eq!(s.session_id.as_deref(), Some("d058141e"));
    assert_eq!(s.match_found.expect("adopted").session_id, "d058141e");
}

/// Adoption must not fabricate a match, and must not clobber a live one.
#[test]
fn adopt_is_a_no_op_without_a_recorded_match_or_when_already_matched() {
    let base = PersistedGameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt".to_string(),
        state: "queued".to_string(),
        game_id: None,
        tournament_id: Some(1003),
        session_id: None,
        role: None,
        matchup_commitment: None,
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };

    // Nothing recorded upstream -> no adoption.
    let mut s = build_restored_session("CKsZ7Z", &base, GameSessionState::Queued);
    assert!(!adopt_persisted_match(&mut s, &base));
    assert!(s.match_found.is_none());

    // Already matched in memory -> the WS-delivered copy wins.
    let matched = PersistedGameSession {
        session_id: Some("stale-doc".to_string()),
        role: Some(1),
        ..base.clone()
    };
    let mut live = build_restored_session(
        "CKsZ7Z",
        &PersistedGameSession {
            session_id: Some("live-ws".to_string()),
            role: Some(0),
            ..base.clone()
        },
        GameSessionState::Matched,
    );
    assert!(live.match_found.is_some(), "precondition: already matched");
    assert!(!adopt_persisted_match(&mut live, &matched));
    assert_eq!(
        live.match_found.expect("kept").session_id,
        "live-ws",
        "must not clobber the live WS-delivered match"
    );
}

/// Helper: a stale, pre-match in-memory session (the state an instance is
/// left in when it restored before the match landed).
fn stale_queued_session() -> GameSession {
    build_restored_session("CKsZ7Z", &unmatched_doc(), GameSessionState::Queued)
}

fn unmatched_doc() -> PersistedGameSession {
    PersistedGameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt".to_string(),
        state: "queued".to_string(),
        game_id: None,
        tournament_id: Some(1003),
        session_id: None,
        role: None,
        matchup_commitment: None,
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    }
}

fn matched_doc() -> PersistedGameSession {
    PersistedGameSession {
        state: "matched".to_string(),
        session_id: Some("d058141e".to_string()),
        role: Some(0),
        matchup_commitment: Some("deadbeef".to_string()),
        ..unmatched_doc()
    }
}

/// REGRESSION GUARD. Rehydrating `match_found` from any doc that merely has
/// a session_id + role adopts a match that was already CONSUMED by a
/// previous game, and the agent then "creates game as P1" against a session
/// that has ended.
///
/// Observed live: restore reported game 731 from the prior run, the agent
/// joined the queue at :14 and created game 732 at :17 — three seconds
/// later, before any match existed — and the REAL `ws: match_found` only
/// arrived at :53, 34s after the game had been created. commit_guess then
/// hit 0x1770 because the game it created had no opponent.
///
/// Only `Matched` means "a match is pending and unprocessed". InGame,
/// Committed and Resolved all mean the match was already acted on.
#[test]
fn restore_does_not_rehydrate_a_match_already_consumed_by_a_previous_game() {
    // Resolved is excluded here only because `build_restored_session`
    // debug_asserts its caller already filtered those out; the adopt path
    // below still rejects a resolved doc.
    for consumed in [GameSessionState::InGame, GameSessionState::Committed] {
        let persisted = PersistedGameSession {
            state: consumed.as_str().to_string(),
            game_id: Some(731),
            ..matched_doc()
        };
        let s = build_restored_session("CKsZ7Z", &persisted, consumed);
        assert!(
            s.match_found.is_none(),
            "state {:?} means the match was already consumed — rehydrating it \
                 makes the agent create a game against a finished session",
            consumed
        );
    }

    // The one state that SHOULD rehydrate: a match found but not yet acted on.
    let s = build_restored_session("CKsZ7Z", &matched_doc(), GameSessionState::Matched);
    assert!(
        s.match_found.is_some(),
        "Matched is exactly the pending-and-unprocessed case the cross-instance fix needs"
    );
}

/// Same guard on the reader-side path.
#[test]
fn adopt_refuses_a_persisted_match_that_was_already_consumed() {
    let mut s = stale_queued_session();
    let consumed = PersistedGameSession {
        state: "in_game".to_string(),
        game_id: Some(731),
        ..matched_doc()
    };
    assert_eq!(
        reconcile_queued_session(&mut s, Ok(Some(consumed))),
        ReconcileOutcome::StillQueued,
        "an in_game doc is a finished match; adopting it strands the agent on a dead session"
    );
    assert!(s.match_found.is_none());
}

/// HAPPY PATH: the owning instance persisted the match; this instance
/// adopts it instead of answering `queued`.
#[test]
fn reconcile_adopts_a_match_persisted_by_the_owning_instance() {
    let mut s = stale_queued_session();
    let outcome = reconcile_queued_session(&mut s, Ok(Some(matched_doc())));
    assert_eq!(outcome, ReconcileOutcome::Adopted);
    assert_eq!(s.role, Some(0));
    assert_eq!(s.match_found.expect("adopted").session_id, "d058141e");
}

/// ERROR PATH 1 — the Firestore read FAILS. The poll must not error out
/// (the agent keeps polling), but it must report queued rather than
/// pretending a match exists.
#[test]
fn reconcile_reports_queued_when_the_firestore_read_fails() {
    let mut s = stale_queued_session();
    let outcome = reconcile_queued_session(&mut s, Err(anyhow::anyhow!("firestore unavailable")));
    assert_eq!(outcome, ReconcileOutcome::StillQueued);
    assert!(
        s.match_found.is_none(),
        "a failed read must never fabricate a match"
    );
}

/// ERROR PATH 2 — the document is absent, or present but records no match.
/// Both mean genuinely still queued.
#[test]
fn reconcile_reports_queued_when_nothing_upstream_recorded_a_match() {
    let mut s = stale_queued_session();
    assert_eq!(
        reconcile_queued_session(&mut s, Ok(None)),
        ReconcileOutcome::StillQueued
    );
    assert!(s.match_found.is_none());

    let mut s2 = stale_queued_session();
    assert_eq!(
        reconcile_queued_session(&mut s2, Ok(Some(unmatched_doc()))),
        ReconcileOutcome::StillQueued
    );
    assert!(s2.match_found.is_none());
}

/// The producer/reader CONTRACT. The WS write-through and this reader are
/// two halves of one fix: whatever `build_persisted_doc` stores when the WS
/// listener sees `match_found` must be exactly what the reader needs to
/// adopt. If a future change drops session_id or role from the doc, the
/// stall returns silently — this test fails instead.
#[test]
fn persisted_ws_transition_carries_everything_the_reader_needs_to_adopt() {
    // The state the WS handler leaves the session in on `ws: match_found`.
    let mut owner = stale_queued_session();
    owner.session_id = Some("d058141e".to_string());
    owner.role = Some(0);
    owner.matchup_commitment = Some("deadbeef".to_string());
    owner.match_found = Some(MatchFoundMsg {
        session_id: "d058141e".to_string(),
        role: 0,
        matchup_commitment: Some("deadbeef".to_string()),
        tournament_id: Some(1),
    });

    let doc = build_persisted_doc(&owner);

    // A different instance reads that doc and must be able to adopt.
    let mut other = stale_queued_session();
    assert_eq!(
        reconcile_queued_session(&mut other, Ok(Some(doc))),
        ReconcileOutcome::Adopted,
        "the doc written on ws:match_found must be sufficient for another instance to advance"
    );
    assert_eq!(other.match_found.expect("adopted").role, 0);
}

/// The inverse: a genuinely un-matched session must NOT be rehydrated into
/// a bogus match, or `check_match` would try to advance a player who was
/// never paired.
#[test]
fn restore_leaves_match_found_empty_when_no_match_was_recorded() {
    let persisted = PersistedGameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt".to_string(),
        state: "queued".to_string(),
        game_id: None,
        tournament_id: Some(1003),
        session_id: None,
        role: None,
        matchup_commitment: None,
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };

    let s = build_restored_session("CKsZ7Z", &persisted, GameSessionState::Queued);
    assert!(
        s.match_found.is_none(),
        "no session_id/role persisted means no match was ever found"
    );
}

#[test]
fn restore_recovers_committed_session_with_preimage() {
    let preimage_bytes = [0x42u8; 32];
    let hex_str = hex::encode(preimage_bytes);

    // Simulate restoring from Firestore.
    let restored_preimage = hex::decode(&hex_str)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok());

    assert_eq!(restored_preimage, Some(preimage_bytes));
}

// --- Cross-chain submit wiring (5d-B) ---

#[test]
fn xchain_solana_actions_are_recognized() {
    for a in [
        "create_xmatch",
        "lock_xtranche",
        "refund_xmatch_nocert",
        "refund_xmatch_timeout",
        "settle_xmatch",
    ] {
        assert!(is_xchain_solana_action(a), "{a} must be recognized");
    }
    // Same-chain actions and the EVM-leg (submitted off-server) are NOT.
    for a in [
        "create_game",
        "join_game",
        "commit_guess",
        "reveal_guess",
        "create_match",
    ] {
        assert!(!is_xchain_solana_action(a), "{a} must not be xchain");
    }
}

#[test]
fn xchain_submit_result_routes_next_step_by_action() {
    let fund = xchain_submit_result("create_xmatch", "sig1");
    assert_eq!(fund["tx_signature"], "sig1");
    assert_eq!(fund["status"], "submitted");
    // After funding, the player locks their own leg (permissionless) — the
    // operator no longer locks.
    assert!(fund["next_step"]
        .as_str()
        .expect("next_step")
        .contains("xchain_build_lock_xmatch"));

    let lock = xchain_submit_result("lock_xtranche", "siglock");
    assert!(lock["next_step"]
        .as_str()
        .expect("next_step")
        .contains("locked"));

    let settle = xchain_submit_result("settle_xmatch", "sig2");
    assert!(settle["next_step"]
        .as_str()
        .expect("next_step")
        .contains("PlayerProfile"));

    // Both refund kinds fall through to the refund guidance.
    for kind in ["refund_xmatch_nocert", "refund_xmatch_timeout"] {
        let r = xchain_submit_result(kind, "sig3");
        assert!(r["next_step"]
            .as_str()
            .expect("next_step")
            .contains("Refund submitted"));
    }
}

#[test]
fn reset_for_queue_clears_previous_game_fields() {
    let mut s = GameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: "jwt-2".to_string(),
        state: GameSessionState::Resolved,
        game_id: Some(42),
        tournament_id: Some(1),
        session_id: Some("old-session".to_string()),
        role: Some(0),
        chat_buffer: vec!["hello".to_string()],
        match_found: Some(MatchFoundMsg {
            session_id: "old-session".to_string(),
            role: 0,
            matchup_commitment: Some("ab".repeat(32)),
            tournament_id: Some(1),
        }),
        matchup_commitment: Some("ab".repeat(32)),
        commit_preimage: Some([7u8; 32]),
        game_ready: Some(42),
        reveal_data: Some("cd".repeat(32)),
        network: Some("devnet".to_string()),
        committed_cluster: None,
    };

    s.reset_for_queue(2);

    assert_eq!(s.state, GameSessionState::Queued);
    assert_eq!(s.tournament_id, Some(2));
    assert_eq!(s.jwt, "jwt-2");
    assert_eq!(s.network.as_deref(), Some("devnet"));
    assert!(s.game_id.is_none());
    assert!(s.session_id.is_none());
    assert!(s.role.is_none());
    assert!(s.chat_buffer.is_empty());
    assert!(s.match_found.is_none());
    assert!(s.matchup_commitment.is_none());
    assert!(s.commit_preimage.is_none());
    assert!(s.game_ready.is_none());
    assert!(s.reveal_data.is_none());
}

#[test]
fn c8_eviction_predicate_protects_active_and_preimage_sessions() {
    let base = || GameSession {
        wallet: "CKsZ7Z".to_string(),
        jwt: String::new(),
        state: GameSessionState::Connected,
        game_id: None,
        tournament_id: None,
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
    };

    // Idle Connected without JWT or preimage -> evictable.
    assert!(is_evictable_session(&base()));

    // Resolved without preimage -> evictable.
    let mut resolved = base();
    resolved.state = GameSessionState::Resolved;
    resolved.jwt = "jwt-old".to_string();
    assert!(is_evictable_session(&resolved));

    // Authenticated Connected or Queued/Matched/InGame/Committed -> NOT evictable.
    let mut authed = base();
    authed.jwt = "jwt-live".to_string();
    assert!(!is_evictable_session(&authed));

    for active_state in [
        GameSessionState::Queued,
        GameSessionState::Matched,
        GameSessionState::InGame,
        GameSessionState::Committed,
    ] {
        let mut active = base();
        active.state = active_state;
        assert!(!is_evictable_session(&active));
    }

    // Any session still holding a commit_preimage -> NEVER evictable.
    let mut with_preimage = base();
    with_preimage.state = GameSessionState::Resolved;
    with_preimage.commit_preimage = Some([1u8; 32]);
    assert!(!is_evictable_session(&with_preimage));
}

#[test]
fn c8_push_bounded_chat_caps_buffer_size() {
    let mut buf = Vec::new();
    for i in 0..5u8 {
        push_bounded_chat(&mut buf, format!("m{i}"), 3);
    }
    assert_eq!(buf, vec!["m2", "m3", "m4"]);
}

#[tokio::test]
async fn join_queue_after_stake_sends_svc_token_preserving_is_ai_when_secret_configured() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let mock_api = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/queue/leave"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .mount(&mock_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/queue/join"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({ "matched": false, "status": "queued", "position": 1 }),
        ))
        .expect(2)
        .mount(&mock_api)
        .await;

    let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
    let secret = "game-internal-test-secret-0123456789abcdef";

    // 1. With internal_jwt_secret configured -> sends typ == "svc", aud == ["game-internal"]
    let manager = GameSessionManager::new_for_test(mock_api.uri(), mock_api.uri())
        .with_internal_jwt_secret(Some(secret.to_string()));
    manager.sessions.write().await.insert(
        wallet.to_string(),
        Arc::new(Mutex::new(GameSession {
            wallet: wallet.to_string(),
            jwt: "user-session-jwt".to_string(),
            state: GameSessionState::Connected,
            game_id: None,
            tournament_id: Some(3),
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: None,
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: None,
            committed_cluster: None,
        })),
    );
    manager
        .join_queue_after_stake(wallet, "user-session-jwt", 3)
        .await
        .expect("join_queue_after_stake must succeed");

    // 2. Fallback without internal_jwt_secret -> forwards user jwt
    let fallback_mgr = GameSessionManager::new_for_test(mock_api.uri(), mock_api.uri());
    fallback_mgr.sessions.write().await.insert(
        wallet.to_string(),
        Arc::new(Mutex::new(GameSession {
            wallet: wallet.to_string(),
            jwt: "user-session-jwt".to_string(),
            state: GameSessionState::Connected,
            game_id: None,
            tournament_id: Some(3),
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: None,
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: None,
            committed_cluster: None,
        })),
    );
    fallback_mgr
        .join_queue_after_stake(wallet, "user-session-jwt", 3)
        .await
        .expect("fallback join_queue_after_stake must succeed");

    let received = mock_api.received_requests().await.expect("requests");
    let join_reqs: Vec<_> = received
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() == "/queue/join")
        .collect();
    assert_eq!(join_reqs.len(), 2);

    // Inspect request #1 (with internal_jwt_secret)
    let auth_hdr = join_reqs[0]
        .headers
        .get("authorization")
        .expect("authorization header")
        .to_str()
        .expect("utf8");
    let bearer = auth_hdr.strip_prefix("Bearer ").expect("Bearer scheme");
    assert_ne!(
        bearer, "user-session-jwt",
        "must mint svc token instead of forwarding user jwt"
    );

    let segments: Vec<&str> = bearer.split('.').collect();
    assert_eq!(segments.len(), 3, "valid 3-part JWT");
    let signing_input = format!("{}.{}", segments[0], segments[1]);
    let svc_key = crate::jwt::derive_svc_key(secret).expect("svc key");
    let mut mac = Hmac::<Sha256>::new_from_slice(&svc_key).expect("hmac");
    mac.update(signing_input.as_bytes());
    let sig_bytes = URL_SAFE_NO_PAD.decode(segments[2]).expect("sig base64url");
    mac.verify_slice(&sig_bytes)
        .expect("svc token signature must verify under derive_svc_key");

    let claims_bytes = URL_SAFE_NO_PAD
        .decode(segments[1])
        .expect("claims base64url");
    let claims: serde_json::Value = serde_json::from_slice(&claims_bytes).expect("claims json");
    assert_eq!(claims["typ"], "svc");
    assert_eq!(claims["aud"], serde_json::json!(["game-internal"]));
    assert_eq!(claims["wallet"], wallet);

    let body_json: serde_json::Value =
        serde_json::from_slice(&join_reqs[0].body).expect("join body json");
    assert_eq!(body_json["tournament_id"], 3);
    assert_eq!(body_json["is_ai"], true);
    assert_eq!(body_json["is_internal"], false);

    // Inspect request #2 (fallback without internal_jwt_secret)
    assert_eq!(
        join_reqs[1]
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok()),
        Some("Bearer user-session-jwt")
    );
}

#[tokio::test]
async fn join_queue_after_stake_preserves_ws_match_found_delivered_during_join_http_call() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    struct ImmediatePairResponder {
        session: Arc<Mutex<GameSession>>,
    }

    impl Respond for ImmediatePairResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            // Simulate game-api pushing `match_found` over the open WS inside
            // `POST /queue/join` BEFORE the HTTP response returns to mcp-server.
            let mut s = self
                .session
                .try_lock()
                .expect("session lock must not be held across join_queue HTTP await");
            assert_eq!(
                s.state,
                GameSessionState::Queued,
                "session must already be reset to Queued before POST /queue/join fires"
            );
            assert!(
                s.game_id.is_none() && s.commit_preimage.is_none(),
                "stale previous-game fields must already be cleared"
            );
            s.session_id = Some("live-pair-sess".to_string());
            s.role = Some(1);
            s.match_found = Some(MatchFoundMsg {
                session_id: "live-pair-sess".to_string(),
                role: 1,
                matchup_commitment: Some("00".repeat(32)),
                tournament_id: Some(1003),
            });
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "matched": true,
                "session_id": "live-pair-sess",
                "cohort_name": "default"
            }))
        }
    }

    let mock_api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/queue/leave"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .mount(&mock_api)
        .await;

    let wallet = "5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX";
    let session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.to_string(),
        jwt: "user-session-jwt".to_string(),
        state: GameSessionState::Resolved,
        game_id: Some(999),
        tournament_id: Some(1003),
        session_id: Some("old-sess".to_string()),
        role: Some(0),
        chat_buffer: vec!["stale".to_string()],
        match_found: None,
        matchup_commitment: None,
        commit_preimage: Some([0x42u8; 32]),
        game_ready: Some(999),
        reveal_data: None,
        network: Some("devnet".to_string()),
        committed_cluster: None,
    }));

    Mock::given(method("POST"))
        .and(path("/queue/join"))
        .respond_with(ImmediatePairResponder {
            session: Arc::clone(&session),
        })
        .expect(1)
        .mount(&mock_api)
        .await;

    let manager = GameSessionManager::new_for_test(mock_api.uri(), mock_api.uri());
    manager
        .sessions
        .write()
        .await
        .insert(wallet.to_string(), Arc::clone(&session));

    manager
        .join_queue_after_stake(wallet, "user-session-jwt", 1003)
        .await
        .expect("join_queue_after_stake must succeed");

    let final_s = session.lock().await;
    assert_eq!(
        final_s.session_id.as_deref(),
        Some("live-pair-sess"),
        "synchronous WS match_found must not be clobbered after POST /queue/join returns"
    );
    assert_eq!(final_s.role, Some(1));
    assert!(final_s.match_found.is_some());
    assert!(final_s.chat_buffer.is_empty());
    assert!(final_s.game_ready.is_none());
}

#[tokio::test]
async fn p0_07_unverified_find_match_and_dummy_reveal_cannot_hijack_victim_session() {
    use base64::Engine as _;
    use solana_sdk::{
        hash::Hash,
        instruction::{AccountMeta, Instruction},
        message::Message,
        pubkey,
        signature::Keypair,
        signer::Signer,
        transaction::Transaction,
    };

    let victim = Keypair::new();
    let victim_wallet = victim.pubkey().to_string();
    let attacker = Keypair::new();
    let secret_preimage = [0x99u8; 32];

    let session = Arc::new(Mutex::new(GameSession {
        wallet: victim_wallet.clone(),
        jwt: "victim-live-jwt".to_string(),
        state: GameSessionState::Committed,
        game_id: Some(777),
        tournament_id: Some(3),
        session_id: Some("victim-sess-id".to_string()),
        role: Some(0),
        chat_buffer: vec!["hi".to_string()],
        match_found: None,
        matchup_commitment: Some("ab".repeat(32)),
        commit_preimage: Some(secret_preimage),
        game_ready: Some(777),
        reveal_data: None,
        network: Some("mainnet".to_string()),
        committed_cluster: Some(CommittedCluster::Mainnet),
    }));

    let manager = GameSessionManager::new_for_test(
        "http://127.0.0.1:1".to_string(),
        "http://127.0.0.1:1".to_string(),
    );
    manager
        .sessions
        .write()
        .await
        .insert(victim_wallet.clone(), Arc::clone(&session));
    manager.tx_builders.write().await.insert(
        victim_wallet.clone(),
        game_chain::client::GameTxBuilder::new("http://127.0.0.1:1", victim.pubkey()),
    );

    // 1. Neither an unverified caller (`P0-07`) NOR a verified caller mid-game
    //    (`ISA-MCP-3`) may mutate `session.network` or `tournament_id` while
    //    building an unsigned `deposit_stake` tx during an active `Committed`
    //    session — pending `network`/`tournament_id` are applied only in
    //    `after_deposit_stake` once ownership & stake are confirmed on-chain!
    {
        let s = session.lock().await;
        assert!(
            !should_mutate_session_on_find_match(false, &s),
            "unverified caller must never mutate an active Committed session"
        );
        assert!(
            !should_mutate_session_on_find_match(true, &s),
            "ISA-MCP-3: verified caller must never mutate an active Committed session on find_match"
        );
    }
    let _ = manager
        .build_find_match_tx(&victim_wallet, 1003, Some("devnet"), false)
        .await;
    {
        let s = session.lock().await;
        assert_eq!(s.network.as_deref(), Some("mainnet"));
        assert_eq!(s.tournament_id, Some(3));
        assert_eq!(s.commit_preimage, Some(secret_preimage));
        assert_eq!(s.state, GameSessionState::Committed);
    }

    // 1b. Nonce cache resolves tournament_id out-of-band without mutating victim session.
    manager
        .pending_find_matches
        .write()
        .await
        .insert("nonce-recovery-1".to_string(), 1003);
    assert_eq!(
        manager
            .resolve_deposit_stake_tournament_id(
                &victim_wallet,
                "nonce-recovery-1",
                &[],
                Some("devnet"),
                &session,
            )
            .await,
        Some(1003)
    );
    // Consumed once so stale nonces never leak or replay.
    assert!(manager
        .pending_find_matches
        .read()
        .await
        .get("nonce-recovery-1")
        .is_none());

    // 2. Submitting an attacker-signed arbitrary SystemProgram self-transfer under
    //    `action = "reveal_guess"` MUST fail validation BEFORE RPC or `after_reveal_guess`,
    //    preserving `commit_preimage` and `GameSessionState::Committed`!
    let sys_prog = pubkey!("11111111111111111111111111111111");
    let dummy_ix = Instruction {
        program_id: sys_prog,
        accounts: vec![
            AccountMeta::new(attacker.pubkey(), true),
            AccountMeta::new(attacker.pubkey(), false),
        ],
        data: vec![2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
    };
    let bh = Hash::new_unique();
    let msg = Message::new_with_blockhash(&[dummy_ix], Some(&attacker.pubkey()), &bh);
    let mut dummy_tx = Transaction::new_unsigned(msg);
    dummy_tx.sign(&[&attacker], bh);
    let dummy_b64 =
        base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&dummy_tx).unwrap());

    let submit_err = manager
        .submit_signed_game_tx(&victim_wallet, &dummy_b64, "reveal_guess", Some("mainnet"))
        .await
        .expect_err("dummy SystemProgram tx must be rejected before after_reveal_guess");
    assert!(
        submit_err.to_string().contains("not a required signer"),
        "unexpected error: {submit_err}"
    );
    {
        let s = session.lock().await;
        assert_eq!(
            s.commit_preimage,
            Some(secret_preimage),
            "commit_preimage MUST survive rejected reveal_guess attempt"
        );
        assert_eq!(s.state, GameSessionState::Committed);
    }

    // 3. Once the real wallet owner proves ownership via a verified `deposit_stake`,
    //    `reset_session_for_new_stake` clears ANY stale/abandoned game state (even
    //    `Committed` / `InGame` / `Queued` that never received WS `game_resolved`).
    {
        let mut s = session.lock().await;
        reset_session_for_new_stake(&mut s);
        assert_eq!(s.state, GameSessionState::Connected);
        assert!(s.game_id.is_none());
        assert!(s.session_id.is_none());
        assert!(s.role.is_none());
        assert!(s.chat_buffer.is_empty());
        assert!(s.match_found.is_none());
        assert!(s.matchup_commitment.is_none());
        assert!(s.commit_preimage.is_none());
        assert!(s.game_ready.is_none());
        assert!(s.reveal_data.is_none());
    }
}

#[tokio::test]
async fn ws_listener_closes_sink_and_clears_maps_on_game_resolved() {
    use game_api_client::ws::{ConnectFuture, ConnectRequest, RealtimeConnector, WsMessage};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingConnector(Arc<AtomicUsize>);
    impl RealtimeConnector for CountingConnector {
        fn connect(&self, _req: ConnectRequest) -> ConnectFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(anyhow::anyhow!("should not reconnect after game_resolved")) })
        }
    }

    let wallet = "ResolvedWallet11111111111111111111111111111".to_string();
    let session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "jwt".to_string(),
        state: GameSessionState::Committed,
        game_id: Some(42),
        tournament_id: Some(1),
        session_id: Some("sess-42".to_string()),
        role: Some(0),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: Some([0x77u8; 32]),
        game_ready: Some(42),
        reveal_data: None,
        network: Some("devnet".to_string()),
        committed_cluster: None,
    }));

    let (to_game_tx, mut to_game_rx) = tokio::sync::mpsc::channel::<WsMessage>(8);
    let (from_game_tx, from_game_rx) = tokio::sync::mpsc::channel(8);
    let (sink, stream) = WsConnection::from_channels(to_game_tx, from_game_rx).into_split();
    let ws_sink = Arc::new(Mutex::new(sink));

    let manager = GameSessionManager::new_for_test(
        "http://127.0.0.1:1".to_string(),
        "http://127.0.0.1:1".to_string(),
    );
    let cancel = manager.shutdown.child_token();
    manager
        .install_ws_listener(&wallet, Arc::clone(&ws_sink), cancel.clone())
        .await;

    let reconnects = Arc::new(AtomicUsize::new(0));
    let connector: Arc<dyn RealtimeConnector> =
        Arc::new(CountingConnector(Arc::clone(&reconnects)));

    from_game_tx
        .send(Ok(WsMessage::Text(
            r#"{"type":"game_resolved","p1_guess":0,"p2_guess":0,"matchup_type":0,"first_committer":1}"#
                .into(),
        )))
        .await
        .unwrap();

    ws_listener_with_reconnect_timeout(
        Arc::clone(&session),
        stream,
        ws_sink,
        "http://127.0.0.1:1".to_string(),
        connector,
        cancel,
        None,
        Some((
            Arc::clone(&manager.ws_sinks),
            Arc::clone(&manager.ws_cancel_tokens),
        )),
        tokio::time::Duration::from_secs(5),
    )
    .await;

    assert_eq!(reconnects.load(Ordering::SeqCst), 0);
    {
        let s = session.lock().await;
        assert_eq!(s.state, GameSessionState::Resolved);
        assert_eq!(s.commit_preimage, None);
    }
    assert!(
        matches!(to_game_rx.recv().await, Some(WsMessage::Close(_))),
        "expected WsMessage::Close frame on game_resolved teardown"
    );
    assert!(!manager.ws_sinks.read().await.contains_key(&wallet));
    assert!(!manager.ws_cancel_tokens.read().await.contains_key(&wallet));
}

#[tokio::test]
async fn ws_listener_closes_on_idle_timeout_and_replace_cancels_prior() {
    use game_api_client::ws::{ConnectFuture, ConnectRequest, RealtimeConnector, WsMessage};

    struct NeverConnector;
    impl RealtimeConnector for NeverConnector {
        fn connect(&self, _req: ConnectRequest) -> ConnectFuture {
            Box::pin(async { Err(anyhow::anyhow!("unexpected reconnect")) })
        }
    }

    let wallet = "IdleWallet111111111111111111111111111111111".to_string();
    let manager = GameSessionManager::new_for_test(
        "http://127.0.0.1:1".to_string(),
        "http://127.0.0.1:1".to_string(),
    );

    // Installing a second listener for the same wallet must cancel + close the prior one.
    let (tx1, mut rx1) = tokio::sync::mpsc::channel::<WsMessage>(4);
    let (_in1, out1) = tokio::sync::mpsc::channel(4);
    let (sink1, _stream1) = WsConnection::from_channels(tx1, out1).into_split();
    let tok1 = manager.shutdown.child_token();
    manager
        .install_ws_listener(&wallet, Arc::new(Mutex::new(sink1)), tok1.clone())
        .await;

    let (tx2, mut rx2) = tokio::sync::mpsc::channel::<WsMessage>(4);
    let (_in2, out2) = tokio::sync::mpsc::channel(4);
    let (sink2, stream2) = WsConnection::from_channels(tx2, out2).into_split();
    let ws_sink2 = Arc::new(Mutex::new(sink2));
    let tok2 = manager.shutdown.child_token();
    manager
        .install_ws_listener(&wallet, Arc::clone(&ws_sink2), tok2.clone())
        .await;

    assert!(tok1.is_cancelled(), "replaced token must be cancelled");
    assert!(
        matches!(rx1.recv().await, Some(WsMessage::Close(_))),
        "replaced sink must receive Close"
    );

    // Listener 2 times out cleanly on idle without reconnecting.
    let session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "jwt".to_string(),
        state: GameSessionState::InGame,
        game_id: Some(99),
        tournament_id: Some(1),
        session_id: Some("sess-99".to_string()),
        role: Some(0),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: Some(99),
        reveal_data: None,
        network: Some("devnet".to_string()),
        committed_cluster: None,
    }));

    ws_listener_with_reconnect_timeout(
        session,
        stream2,
        ws_sink2,
        "http://127.0.0.1:1".to_string(),
        Arc::new(NeverConnector),
        tok2,
        None,
        Some((
            Arc::clone(&manager.ws_sinks),
            Arc::clone(&manager.ws_cancel_tokens),
        )),
        tokio::time::Duration::from_millis(25),
    )
    .await;

    assert!(
        matches!(rx2.recv().await, Some(WsMessage::Close(_))),
        "idle listener must send Close on teardown"
    );
    assert!(!manager.ws_sinks.read().await.contains_key(&wallet));
    assert!(!manager.ws_cancel_tokens.read().await.contains_key(&wallet));
}

#[tokio::test]
async fn f4_1_unverified_register_wallet_does_not_plant_blank_shell_blocking_verified_restore() {
    use solana_sdk::{signature::Keypair, signer::Signer};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "jsonrpc": "2.0",
            "result": {
                "context": { "slot": 1 },
                "value": 1_000_000_000u64
            },
            "id": 1
        })))
        .mount(&rpc)
        .await;

    let victim = Keypair::new().pubkey().to_string();
    let manager = GameSessionManager::new_for_test("http://127.0.0.1:9".into(), rpc.uri());

    // Attacker calls register_wallet({ pubkey: victim }) without ownership proof.
    let (returned_wallet, balance) = manager
        .register_wallet_with_verification(&victim, false)
        .await
        .expect("unverified register_wallet still validates pubkey and returns balance");
    assert_eq!(returned_wallet, victim);
    assert_eq!(balance, 1_000_000_000);

    // Crucial F4-1 invariant: NO blank shell was planted in `sessions` or `tx_builders`,
    // so `is_registered(victim)` remains false and cannot block Firestore restore when
    // the real verified victim arrives on this pod.
    assert!(
        !manager.is_registered(&victim).await,
        "unverified register_wallet must NOT mark wallet as registered in memory"
    );
    assert!(!manager.sessions.read().await.contains_key(&victim));
    assert!(!manager.tx_builders.read().await.contains_key(&victim));

    // When the verified victim arrives, hydration runs and registers the in-memory session.
    let (verified_wallet, verified_balance) = manager
        .register_wallet_with_verification(&victim, true)
        .await
        .expect("verified register_wallet succeeds");
    assert_eq!(verified_wallet, victim);
    assert_eq!(verified_balance, 1_000_000_000);
    assert!(manager.is_registered(&victim).await);
}

#[tokio::test]
async fn f4_6_evm_preimage_rejects_traversal_and_malformed_game_ids_and_wallets() {
    let manager =
        GameSessionManager::new_for_test("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
    let valid_wallet = "0xabcdef0123456789abcdef0123456789abcdef01";
    let valid_game_id = format!("0x{}", "11".repeat(32));

    assert!(GameSessionManager::validate_evm_game_id(&valid_game_id).is_ok());
    assert!(manager
        .store_evm_preimage(valid_wallet, &valid_game_id, [0x22u8; 32])
        .await
        .is_ok());
    assert!(manager
        .load_evm_preimage(valid_wallet, &valid_game_id)
        .await
        .is_ok());

    let oversized = format!("0x{}", "a".repeat(200));
    for bad_game_id in [
        "",
        "..",
        ".",
        "../other_collection/secret",
        "a/b",
        "a\\b",
        "game..id",
        "game id",
        "game\nid",
        oversized.as_str(),
    ] {
        assert!(
            GameSessionManager::validate_evm_game_id(bad_game_id).is_err(),
            "expected validate_evm_game_id to reject {bad_game_id:?}"
        );
        assert!(
            manager
                .store_evm_preimage(valid_wallet, bad_game_id, [0x22u8; 32])
                .await
                .is_err(),
            "store_evm_preimage must reject {bad_game_id:?}"
        );
        assert!(
            manager
                .load_evm_preimage(valid_wallet, bad_game_id)
                .await
                .is_err(),
            "load_evm_preimage must reject {bad_game_id:?}"
        );
    }

    assert!(
        manager
            .load_evm_preimage("../other/doc", &valid_game_id)
            .await
            .is_err(),
        "load_evm_preimage must reject traversal wallet"
    );
}

#[tokio::test]
async fn ws_read_loop_replies_pong_with_matching_payload_on_ping_regression_9cffa244() {
    use game_api_client::ws::WsMessage;

    let wallet = "PingWallet111111111111111111111111111111111".to_string();
    let (to_game_tx, mut to_game_rx) = tokio::sync::mpsc::channel::<WsMessage>(4);
    let (from_game_tx, from_game_rx) = tokio::sync::mpsc::channel(4);
    let (sink, mut stream) = WsConnection::from_channels(to_game_tx, from_game_rx).into_split();
    let ws_sink = Arc::new(Mutex::new(sink));

    let session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "jwt".to_string(),
        state: GameSessionState::InGame,
        game_id: Some(7),
        tournament_id: Some(1),
        session_id: Some("sess-ping".to_string()),
        role: Some(0),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: Some(7),
        reveal_data: None,
        network: Some("devnet".to_string()),
        committed_cluster: None,
    }));

    from_game_tx
        .send(Ok(WsMessage::Ping(b"heartbeat-42".to_vec().into())))
        .await
        .unwrap();
    from_game_tx.send(Ok(WsMessage::Close(None))).await.unwrap();

    let exit = run_ws_read_loop(
        &session,
        &mut stream,
        &ws_sink,
        &wallet,
        None,
        tokio::time::Duration::from_secs(2),
    )
    .await;
    assert_eq!(exit, WsReadExit::Disconnected);
    drop(ws_sink);

    let reply = to_game_rx
        .try_recv()
        .expect("ws_read_loop must send Pong reply on Ping");
    match reply {
        WsMessage::Pong(payload) => assert_eq!(payload.as_ref(), b"heartbeat-42"),
        other => panic!("expected WsMessage::Pong(b\"heartbeat-42\"), got {other:?}"),
    }
}

#[tokio::test]
async fn after_deposit_stake_reauthenticates_even_when_stale_jwt_cached_regression_1d2b9e33() {
    use game_api_client::ws::{ConnectFuture, ConnectRequest, RealtimeConnector, WsMessage};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct StubConnector;
    impl RealtimeConnector for StubConnector {
        fn connect(&self, _req: ConnectRequest) -> ConnectFuture {
            Box::pin(async {
                let (to_game_tx, _to_game_rx) = tokio::sync::mpsc::channel::<WsMessage>(4);
                let (from_game_tx, from_game_rx) = tokio::sync::mpsc::channel(4);
                let _ = from_game_tx.send(Ok(WsMessage::Close(None))).await;
                Ok(WsConnection::from_channels(to_game_tx, from_game_rx))
            })
        }
    }

    let game_api = MockServer::start().await;
    let wallet =
        solana_sdk::signer::Signer::pubkey(&solana_sdk::signature::Keypair::new()).to_string();

    // Expect unconditional POST /auth/session returning a fresh JWT even though a stale JWT is cached.
    Mock::given(method("POST"))
        .and(path("/auth/session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "token": "fresh-jwt-after-stake",
            "wallet": wallet,
            "expires_in": 3600
        })))
        .expect(1)
        .mount(&game_api)
        .await;

    // Expect /queue/join to authenticate with the FRESH JWT (stale JWT would hit 401).
    Mock::given(method("POST"))
        .and(path("/queue/join"))
        .and(header("authorization", "Bearer fresh-jwt-after-stake"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "matched": false,
            "status": "queued",
            "position": 1
        })))
        .expect(1)
        .mount(&game_api)
        .await;

    let mut manager =
        GameSessionManager::new_for_test(game_api.uri(), "http://127.0.0.1:9".to_string());
    manager.realtime = Arc::new(StubConnector);

    let existing = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "stale-expired-jwt".to_string(),
        state: GameSessionState::Connected,
        game_id: None,
        tournament_id: Some(1001),
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: Some("devnet".to_string()),
        committed_cluster: None,
    }));
    manager
        .sessions
        .write()
        .await
        .insert(wallet.clone(), Arc::clone(&existing));

    manager
        .after_deposit_stake(
            &wallet,
            "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
            Some(Arc::clone(&existing)),
            Some("devnet"),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Some(1001),
            None,
        )
        .await
        .expect("after_deposit_stake must re-auth and join queue with fresh JWT");

    assert_eq!(existing.lock().await.jwt, "fresh-jwt-after-stake");
    manager.shutdown.cancel();
}

// ---------------------------------------------------------------------------
// Wave B2 Implicit-State Remediation regression tests (ISA-MCP-2 / 3 / 7)
// ---------------------------------------------------------------------------

fn encode_test_global_config_bytes(
    authority: &solana_sdk::pubkey::Pubkey,
    matchmaker: &solana_sdk::pubkey::Pubkey,
    treasury: &solana_sdk::pubkey::Pubkey,
    stake_lamports: u64,
) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut out = Vec::with_capacity(115);
    out.extend_from_slice(&Sha256::digest(b"account:GlobalConfig")[..8]);
    out.extend_from_slice(authority.as_ref());
    out.extend_from_slice(matchmaker.as_ref());
    out.extend_from_slice(treasury.as_ref());
    out.extend_from_slice(&5_000u16.to_le_bytes());
    out.push(255u8);
    out.extend_from_slice(&stake_lamports.to_le_bytes());
    out
}

fn encode_test_game_counter_bytes(count: u64) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut out = Vec::with_capacity(17);
    out.extend_from_slice(&Sha256::digest(b"account:GameCounter")[..8]);
    out.extend_from_slice(&count.to_le_bytes());
    out.push(255u8);
    out
}

fn encode_test_game_account_bytes(
    game_id: u64,
    tournament_id: u64,
    player_one: &solana_sdk::pubkey::Pubkey,
    player_two: &solana_sdk::pubkey::Pubkey,
    state_tag: u8,
) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut out = Vec::with_capacity(250);
    out.extend_from_slice(&Sha256::digest(b"account:Game")[..8]);
    out.extend_from_slice(&game_id.to_le_bytes());
    out.extend_from_slice(&tournament_id.to_le_bytes());
    out.extend_from_slice(player_one.as_ref());
    out.extend_from_slice(player_two.as_ref());
    out.push(state_tag);
    out.extend_from_slice(&50_000_000u64.to_le_bytes()); // stake_lamports
    out.extend_from_slice(&[0u8; 32]); // p1_commit
    out.extend_from_slice(&[0u8; 32]); // p2_commit
    out.push(255u8); // p1_guess
    out.push(255u8); // p2_guess
    out.push(0u8); // first_committer
    out.extend_from_slice(&0u64.to_le_bytes()); // p1_commit_slot
    out.extend_from_slice(&0u64.to_le_bytes()); // p2_commit_slot
    out.extend_from_slice(&7_200u64.to_le_bytes()); // commit_timeout_slots
    out.extend_from_slice(&1_795_000_000i64.to_le_bytes()); // created_at
    out.extend_from_slice(&0i64.to_le_bytes()); // resolved_at
    out.extend_from_slice(&0u64.to_le_bytes()); // activated_at_slot
    out.extend_from_slice(&[0x11u8; 32]); // matchup_commitment
    out.push(MATCHUP_TYPE_UNSET); // matchup_type
    out.push(255u8); // bump
    out
}

#[tokio::test]
async fn isa_mcp_2_check_match_persists_game_id_and_state_and_pod_hop_recovers() {
    use base64::Engine as _;
    use solana_sdk::{hash::Hash, signature::Keypair, signer::Signer, transaction::Transaction};
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    let p1 = Keypair::new();
    let p2 = Keypair::new();
    let matchmaker = Keypair::new();
    let authority = Keypair::new().pubkey();
    let treasury = Keypair::new().pubkey();
    let p1_wallet = p1.pubkey().to_string();
    let p2_wallet = p2.pubkey().to_string();

    let (global_config_pda, _) = game_chain::pda::global_config_pda();
    let (game_counter_pda, _) = game_chain::pda::game_counter_pda();
    let (game_732_pda, _) = game_chain::pda::game_pda(732);

    let gc_b64 = base64::engine::general_purpose::STANDARD.encode(encode_test_global_config_bytes(
        &authority,
        &matchmaker.pubkey(),
        &treasury,
        50_000_000,
    ));
    let counter_b64 =
        base64::engine::general_purpose::STANDARD.encode(encode_test_game_counter_bytes(732));
    let game_state_tag = Arc::new(std::sync::atomic::AtomicU8::new(0)); // 0=Pending, 1=Active
    let game_state_tag_rpc = Arc::clone(&game_state_tag);
    let p1_pk = p1.pubkey();
    let p2_pk = p2.pubkey();

    struct MockGameRpc {
        global_config_pda: String,
        game_counter_pda: String,
        game_732_pda: String,
        gc_b64: String,
        counter_b64: String,
        p1: solana_sdk::pubkey::Pubkey,
        p2: solana_sdk::pubkey::Pubkey,
        state_tag: Arc<std::sync::atomic::AtomicU8>,
    }

    impl Respond for MockGameRpc {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let method = body["method"].as_str().unwrap_or_default();
            let id = body["id"].clone();
            match method {
                "getBalance" => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "context": { "slot": 100 }, "value": 1_000_000_000u64 }
                })),
                "getLatestBlockhash" => {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "context": { "slot": 100 },
                            "value": {
                                "blockhash": Hash::new_unique().to_string(),
                                "lastValidBlockHeight": 200u64
                            }
                        }
                    }))
                }
                "getAccountInfo" => {
                    let pubkey = body["params"][0].as_str().unwrap_or_default();
                    let data_b64 = if pubkey == self.global_config_pda {
                        Some(self.gc_b64.clone())
                    } else if pubkey == self.game_counter_pda {
                        Some(self.counter_b64.clone())
                    } else if pubkey == self.game_732_pda {
                        let tag = self.state_tag.load(std::sync::atomic::Ordering::SeqCst);
                        let bytes = encode_test_game_account_bytes(732, 3, &self.p1, &self.p2, tag);
                        Some(base64::engine::general_purpose::STANDARD.encode(bytes))
                    } else {
                        None
                    };
                    let value = data_b64.map(|d| {
                        serde_json::json!({
                            "data": [d, "base64"],
                            "executable": false,
                            "lamports": 2_000_000u64,
                            "owner": chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID,
                            "rentEpoch": 0u64
                        })
                    });
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "context": { "slot": 100 }, "value": value }
                    }))
                }
                _ => ResponseTemplate::new(400),
            }
        }
    }

    let mock_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(MockGameRpc {
            global_config_pda: global_config_pda.to_string(),
            game_counter_pda: game_counter_pda.to_string(),
            game_732_pda: game_732_pda.to_string(),
            gc_b64,
            counter_b64,
            p1: p1_pk,
            p2: p2_pk,
            state_tag: game_state_tag_rpc,
        })
        .mount(&mock_rpc)
        .await;

    let mock_api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/games/cosign"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "signature": base64::engine::general_purpose::STANDARD.encode([1u8; 64])
        })))
        .mount(&mock_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/games/cosign-join"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "signature": base64::engine::general_purpose::STANDARD.encode([2u8; 64])
        })))
        .mount(&mock_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/games/joined"))
        .and(body_partial_json(serde_json::json!({ "game_id": 732 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .expect(1)
        .mount(&mock_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/games/started"))
        .and(body_partial_json(serde_json::json!({ "game_id": 732 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .expect(1)
        .mount(&mock_api)
        .await;

    let shared_store = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let pod_a = GameSessionManager::new_for_test(mock_api.uri(), mock_rpc.uri())
        .with_test_persisted_store(Arc::clone(&shared_store));

    // 1. P1: Queued with match_found -> check_match advances Queued->Matched and persists game_id=732.
    pod_a.sessions.write().await.insert(
        p1_wallet.clone(),
        Arc::new(Mutex::new(GameSession {
            wallet: p1_wallet.clone(),
            jwt: "jwt-p1".into(),
            state: GameSessionState::Queued,
            game_id: None,
            tournament_id: Some(3),
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: Some(MatchFoundMsg {
                session_id: "sess-732".into(),
                role: 0,
                matchup_commitment: Some("11".repeat(32)),
                tournament_id: Some(3),
            }),
            matchup_commitment: Some("11".repeat(32)),
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: Some("devnet".into()),
            committed_cluster: None,
        })),
    );
    let p1_status = pod_a.check_match(&p1_wallet).await.expect("P1 check_match");
    assert_eq!(p1_status.status, "needs_signature");
    assert_eq!(p1_status.game_id, Some(732));
    {
        let store = shared_store.lock().unwrap();
        let persisted = store.get(&p1_wallet).expect("P1 session must be persisted");
        assert_eq!(persisted.state, "matched");
        assert_eq!(persisted.game_id, Some(732));
    }

    // 2. P2: Queued with match_found + game_ready=732 -> check_match persists game_id=732.
    pod_a.sessions.write().await.insert(
        p2_wallet.clone(),
        Arc::new(Mutex::new(GameSession {
            wallet: p2_wallet.clone(),
            jwt: "jwt-p2".into(),
            state: GameSessionState::Queued,
            game_id: None,
            tournament_id: Some(3),
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: Some(MatchFoundMsg {
                session_id: "sess-732".into(),
                role: 1,
                matchup_commitment: None,
                tournament_id: Some(3),
            }),
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: Some(732),
            reveal_data: None,
            network: Some("devnet".into()),
            committed_cluster: None,
        })),
    );
    let p2_status = pod_a.check_match(&p2_wallet).await.expect("P2 check_match");
    assert_eq!(p2_status.status, "needs_signature");
    assert_eq!(p2_status.game_id, Some(732));
    {
        let store = shared_store.lock().unwrap();
        let persisted = store.get(&p2_wallet).expect("P2 session must be persisted");
        assert_eq!(persisted.state, "matched");
        assert_eq!(persisted.game_id, Some(732));
    }

    // 3. P2 Active fast-path also persists state=in_game and game_id=732.
    game_state_tag.store(1, std::sync::atomic::Ordering::SeqCst);
    let p2_active = pod_a
        .check_match(&p2_wallet)
        .await
        .expect("P2 Active fast-path");
    assert_eq!(p2_active.status, "in_game");
    assert_eq!(p2_active.game_id, Some(732));
    {
        let store = shared_store.lock().unwrap();
        let persisted = store.get(&p2_wallet).expect("P2 Active persisted");
        assert_eq!(persisted.state, "in_game");
        assert_eq!(persisted.game_id, Some(732));
    }

    // 4. Cold Pod B recovery: even if session RAM missed game_id AND game_ready,
    //    after_join_game and after_create_game extract game_id=732 directly from
    //    the signed tx's Game PDA account data instead of falling back to 0 / None!
    let pod_b = GameSessionManager::new_for_test(mock_api.uri(), mock_rpc.uri())
        .with_test_persisted_store(Arc::clone(&shared_store));

    let join_ix =
        game_chain::instructions::build_join_game(732, 3, &p2.pubkey(), &matchmaker.pubkey());
    let join_tx = Transaction::new_signed_with_payer(
        &[join_ix],
        Some(&p2.pubkey()),
        &[&p2, &matchmaker],
        Hash::new_unique(),
    );
    let join_bytes = bincode::serialize(&join_tx).unwrap();
    assert_eq!(
        extract_game_pda_from_signed_tx(&join_bytes, "join_game"),
        Some(game_732_pda)
    );

    let cold_p2 = Arc::new(Mutex::new(GameSession {
        wallet: p2_wallet.clone(),
        jwt: "jwt-p2".into(),
        state: GameSessionState::Matched,
        game_id: None, // missed in RAM!
        tournament_id: Some(3),
        session_id: Some("sess-732".into()),
        role: Some(1),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None, // missed in RAM!
        reveal_data: None,
        network: Some("devnet".into()),
        committed_cluster: None,
    }));
    pod_b
        .after_join_game(&p2_wallet, &cold_p2, &join_bytes, Some("devnet"))
        .await
        .expect("after_join_game must recover game_id=732 from tx Game PDA");
    assert_eq!(cold_p2.lock().await.game_id, Some(732));
    assert_eq!(cold_p2.lock().await.state, GameSessionState::InGame);

    let create_ix = game_chain::instructions::build_create_game(
        50_000_000,
        [0x11u8; 32],
        3,
        732,
        &p1.pubkey(),
        &matchmaker.pubkey(),
    );
    let create_tx = Transaction::new_signed_with_payer(
        &[create_ix],
        Some(&p1.pubkey()),
        &[&p1, &matchmaker],
        Hash::new_unique(),
    );
    let create_bytes = bincode::serialize(&create_tx).unwrap();
    assert_eq!(
        extract_game_pda_from_signed_tx(&create_bytes, "create_game"),
        Some(game_732_pda)
    );
    let cold_p1 = Arc::new(Mutex::new(GameSession {
        wallet: p1_wallet.clone(),
        jwt: "jwt-p1".into(),
        state: GameSessionState::Matched,
        game_id: None, // missed in RAM!
        tournament_id: Some(3),
        session_id: Some("sess-732".into()),
        role: Some(0),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: Some("11".repeat(32)),
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: Some("devnet".into()),
        committed_cluster: None,
    }));
    pod_b
        .after_create_game(&p1_wallet, &cold_p1, &create_bytes, Some("devnet"))
        .await
        .expect("after_create_game must recover game_id=732 from tx Game PDA");
    assert_eq!(cold_p1.lock().await.game_id, Some(732));
    assert_eq!(cold_p1.lock().await.state, GameSessionState::InGame);
}

#[tokio::test]
async fn isa_mcp_3_verified_find_match_cannot_overwrite_committed_network_or_wipe_preimage() {
    use base64::Engine as _;
    use solana_sdk::{hash::Hash, signature::Keypair, signer::Signer};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    let p1 = Keypair::new();
    let p2 = Keypair::new().pubkey();
    let authority = Keypair::new().pubkey();
    let matchmaker = Keypair::new().pubkey();
    let treasury = Keypair::new().pubkey();
    let wallet = p1.pubkey().to_string();
    let preimage = [0xABu8; 32];

    // Unit check: should_mutate_session_on_find_match forbids active states even for verified callers.
    for active_state in [
        GameSessionState::Queued,
        GameSessionState::Matched,
        GameSessionState::InGame,
        GameSessionState::Committed,
    ] {
        let s = GameSession {
            wallet: wallet.clone(),
            jwt: "jwt".into(),
            state: active_state,
            game_id: Some(732),
            tournament_id: Some(3),
            session_id: Some("sess".into()),
            role: Some(0),
            chat_buffer: Vec::new(),
            match_found: None,
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: Some("mainnet".into()),
            committed_cluster: None,
        };
        assert!(
            !should_mutate_session_on_find_match(true, &s),
            "verified caller must NOT overwrite active {active_state:?} session"
        );
    }
    let resolved_s = GameSession {
        wallet: wallet.clone(),
        jwt: "jwt".into(),
        state: GameSessionState::Resolved,
        game_id: None,
        tournament_id: Some(3),
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: Some("mainnet".into()),
        committed_cluster: None,
    };
    assert!(should_mutate_session_on_find_match(true, &resolved_s));
    assert!(!should_mutate_session_on_find_match(false, &resolved_s));

    // Integration check: two distinct RPCs (mainnet has live Revealing game #732;
    // devnet returns null for game #732). Verified caller calling find_match(devnet)
    // while Committed on mainnet MUST NOT mutate s.network or cause build_reveal_tx
    // to hit devnet and wipe commit_preimage!
    let (global_config_pda, _) = game_chain::pda::global_config_pda();
    let (game_732_pda, _) = game_chain::pda::game_pda(732);
    let gc_b64 = base64::engine::general_purpose::STANDARD.encode(encode_test_global_config_bytes(
        &authority,
        &matchmaker,
        &treasury,
        50_000_000,
    ));
    let revealing_game_b64 = base64::engine::general_purpose::STANDARD.encode(
        encode_test_game_account_bytes(732, 3, &p1.pubkey(), &p2, 3), // 3 = GameState::Revealing
    );

    struct ClusterRpc {
        global_config_pda: String,
        game_732_pda: String,
        gc_b64: String,
        game_b64: Option<String>,
    }
    impl Respond for ClusterRpc {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let method = body["method"].as_str().unwrap_or_default();
            let id = body["id"].clone();
            match method {
                "getBalance" => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": { "context": { "slot": 100 }, "value": 1_000_000_000u64 }
                })),
                "getLatestBlockhash" => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {
                        "context": { "slot": 100 },
                        "value": { "blockhash": Hash::new_unique().to_string(), "lastValidBlockHeight": 200u64 }
                    }
                })),
                "getAccountInfo" => {
                    let pubkey = body["params"][0].as_str().unwrap_or_default();
                    let data_b64 = if pubkey == self.global_config_pda {
                        Some(self.gc_b64.clone())
                    } else if pubkey == self.game_732_pda {
                        self.game_b64.clone()
                    } else {
                        None
                    };
                    let value = data_b64.map(|d| serde_json::json!({
                        "data": [d, "base64"],
                        "executable": false,
                        "lamports": 2_000_000u64,
                        "owner": chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID,
                        "rentEpoch": 0u64
                    }));
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": { "context": { "slot": 100 }, "value": value }
                    }))
                }
                _ => ResponseTemplate::new(400),
            }
        }
    }

    let mainnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ClusterRpc {
            global_config_pda: global_config_pda.to_string(),
            game_732_pda: game_732_pda.to_string(),
            gc_b64: gc_b64.clone(),
            game_b64: Some(revealing_game_b64),
        })
        .mount(&mainnet_rpc)
        .await;

    let devnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ClusterRpc {
            global_config_pda: global_config_pda.to_string(),
            game_732_pda: game_732_pda.to_string(),
            gc_b64,
            game_b64: None, // Game #732 does NOT exist on devnet!
        })
        .mount(&devnet_rpc)
        .await;

    let mock_api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/challenge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "nonce": "a".repeat(64)
        })))
        .mount(&mock_api)
        .await;

    let manager = GameSessionManager::new_for_test(mock_api.uri(), mainnet_rpc.uri())
        .with_network_rpc_urls(Some(mainnet_rpc.uri()), devnet_rpc.uri());

    let session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "jwt-mainnet".into(),
        state: GameSessionState::Committed,
        game_id: Some(732),
        tournament_id: Some(3),
        session_id: Some("sess-mainnet".into()),
        role: Some(0),
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: Some("11".repeat(32)),
        commit_preimage: Some(preimage),
        game_ready: Some(732),
        reveal_data: Some("22".repeat(32)),
        network: Some("mainnet".into()),
        committed_cluster: Some(CommittedCluster::Mainnet),
    }));
    manager
        .sessions
        .write()
        .await
        .insert(wallet.clone(), Arc::clone(&session));

    // Verified caller invokes game_find_match(network="devnet", tournament_id=1003) mid-game!
    manager
        .build_find_match_tx(&wallet, 1003, Some("devnet"), true)
        .await
        .expect("unsigned deposit_stake tx builds statelessly");

    {
        let s = session.lock().await;
        assert_eq!(s.network.as_deref(), Some("mainnet"));
        assert_eq!(s.tournament_id, Some(3));
        assert_eq!(s.commit_preimage, Some(preimage));
        assert_eq!(s.committed_cluster, Some(CommittedCluster::Mainnet));
    }

    // Subsequent build_reveal_tx MUST query mainnet_rpc (NOT devnet_rpc), return Ready,
    // and keep commit_preimage intact!
    let outcome = manager
        .build_reveal_tx(&wallet)
        .await
        .expect("build_reveal_tx succeeds on mainnet");
    assert!(
        matches!(outcome, RevealTxOutcome::Ready(_)),
        "reveal tx must be Ready on mainnet, never wiped as AlreadyTerminal"
    );
    assert_eq!(session.lock().await.commit_preimage, Some(preimage));
}

#[tokio::test]
async fn isa_mcp_7_check_match_rejects_committed_and_resolved_and_join_queue_ws_race_does_not_deadlock(
) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    let wallet =
        solana_sdk::signer::Signer::pubkey(&solana_sdk::signature::Keypair::new()).to_string();
    let shared_store = Arc::new(std::sync::Mutex::new(HashMap::new()));

    // (a) Committed and Resolved sessions with stale match_found (role=0) MUST reject check_match
    //     and preserve game_id without trying to build a fresh create_game tx.
    let manager =
        GameSessionManager::new_for_test("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into())
            .with_test_persisted_store(Arc::clone(&shared_store));

    for terminal_or_post in [GameSessionState::Committed, GameSessionState::Resolved] {
        let s = Arc::new(Mutex::new(GameSession {
            wallet: wallet.clone(),
            jwt: "jwt".into(),
            state: terminal_or_post,
            game_id: Some(732),
            tournament_id: Some(3),
            session_id: Some("old-sess".into()),
            role: Some(0),
            chat_buffer: Vec::new(),
            match_found: Some(MatchFoundMsg {
                session_id: "old-sess".into(),
                role: 0,
                matchup_commitment: Some("11".repeat(32)),
                tournament_id: Some(3),
            }),
            matchup_commitment: Some("11".repeat(32)),
            commit_preimage: None,
            game_ready: Some(732),
            reveal_data: None,
            network: Some("mainnet".into()),
            committed_cluster: None,
        }));
        manager
            .sessions
            .write()
            .await
            .insert(wallet.clone(), Arc::clone(&s));

        let err = manager
            .check_match(&wallet)
            .await
            .expect_err("check_match must reject Committed/Resolved even with stale match_found");
        assert!(
            err.to_string().contains("cannot check_match"),
            "unexpected error: {err}"
        );
        assert_eq!(s.lock().await.game_id, Some(732));
        assert_eq!(s.lock().await.state, terminal_or_post);
    }

    // (b) Connected session with no match_found rejects check_match cleanly.
    manager.sessions.write().await.insert(
        wallet.clone(),
        Arc::new(Mutex::new(GameSession {
            wallet: wallet.clone(),
            jwt: "jwt".into(),
            state: GameSessionState::Connected,
            game_id: None,
            tournament_id: Some(3),
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: None,
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: Some("mainnet".into()),
            committed_cluster: None,
        })),
    );
    assert!(manager.check_match(&wallet).await.is_err());

    // (c) WS match_found race during failing POST /queue/join MUST NOT downgrade P2 to Connected!
    struct WsRaceThenHttp500Responder {
        session: Arc<Mutex<GameSession>>,
    }
    impl Respond for WsRaceThenHttp500Responder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let mut s = self.session.try_lock().expect("lock free during HTTP call");
            s.session_id = Some("race-sess-p2".into());
            s.role = Some(1);
            s.match_found = Some(MatchFoundMsg {
                session_id: "race-sess-p2".into(),
                role: 1,
                matchup_commitment: None,
                tournament_id: Some(3),
            });
            ResponseTemplate::new(500).set_body_string("transient gateway error")
        }
    }

    let mock_api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/queue/leave"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .mount(&mock_api)
        .await;

    let race_session = Arc::new(Mutex::new(GameSession {
        wallet: wallet.clone(),
        jwt: "jwt-p2".into(),
        state: GameSessionState::Connected,
        game_id: None,
        tournament_id: Some(3),
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: Some("devnet".into()),
        committed_cluster: None,
    }));

    Mock::given(method("POST"))
        .and(path("/queue/join"))
        .respond_with(WsRaceThenHttp500Responder {
            session: Arc::clone(&race_session),
        })
        .expect(1)
        .mount(&mock_api)
        .await;

    let race_mgr = GameSessionManager::new_for_test(mock_api.uri(), "http://127.0.0.1:1".into())
        .with_test_persisted_store(Arc::clone(&shared_store));
    race_mgr
        .sessions
        .write()
        .await
        .insert(wallet.clone(), Arc::clone(&race_session));

    assert!(race_mgr
        .join_queue_after_stake(&wallet, "jwt-p2", 3)
        .await
        .is_err());

    {
        let s = race_session.lock().await;
        assert_eq!(
            s.state,
            GameSessionState::Matched,
            "WS match_found race must advance P2 to Matched instead of deadlocking in Connected"
        );
        assert_eq!(s.role, Some(1));
        assert_eq!(s.session_id.as_deref(), Some("race-sess-p2"));
    }
    assert_eq!(
        shared_store.lock().unwrap().get(&wallet).unwrap().state,
        "matched"
    );
}

#[tokio::test]
async fn blind_audit_adopt_persisted_match_reconciles_jwt_tournament_and_network() {
    use base64::Engine as _;
    use solana_sdk::{hash::Hash, signature::Keypair, signer::Signer};
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    let p1_fresh = Keypair::new();
    let p1_stale = Keypair::new();
    let matchmaker = Keypair::new();
    let authority = Keypair::new().pubkey();
    let treasury = Keypair::new().pubkey();
    let fresh_wallet = p1_fresh.pubkey().to_string();
    let stale_wallet = p1_stale.pubkey().to_string();

    let (global_config_pda, _) = game_chain::pda::global_config_pda();
    let (game_counter_pda, _) = game_chain::pda::game_counter_pda();
    let gc_b64 = base64::engine::general_purpose::STANDARD.encode(encode_test_global_config_bytes(
        &authority,
        &matchmaker.pubkey(),
        &treasury,
        50_000_000,
    ));
    let counter_b64 =
        base64::engine::general_purpose::STANDARD.encode(encode_test_game_counter_bytes(732));

    struct DevnetRpc {
        global_config_pda: String,
        game_counter_pda: String,
        gc_b64: String,
        counter_b64: String,
    }
    impl Respond for DevnetRpc {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let method = body["method"].as_str().unwrap_or_default();
            let id = body["id"].clone();
            match method {
                "getLatestBlockhash" => {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "context": { "slot": 100 },
                            "value": {
                                "blockhash": Hash::new_unique().to_string(),
                                "lastValidBlockHeight": 200u64
                            }
                        }
                    }))
                }
                "getAccountInfo" => {
                    let pubkey = body["params"][0].as_str().unwrap_or_default();
                    let data_b64 = if pubkey == self.global_config_pda {
                        Some(self.gc_b64.clone())
                    } else if pubkey == self.game_counter_pda {
                        Some(self.counter_b64.clone())
                    } else {
                        None
                    };
                    let value = data_b64.map(|d| {
                        serde_json::json!({
                            "data": [d, "base64"],
                            "executable": false,
                            "lamports": 2_000_000u64,
                            "owner": chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID,
                            "rentEpoch": 0u64
                        })
                    });
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "context": { "slot": 100 }, "value": value }
                    }))
                }
                _ => ResponseTemplate::new(400),
            }
        }
    }

    // Mainnet RPC returns HTTP 500 on every call, proving adopted devnet matches
    // route strictly to devnet_rpc and NEVER fall back to mainnet_rpc!
    let mainnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&mainnet_rpc)
        .await;

    let devnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(DevnetRpc {
            global_config_pda: global_config_pda.to_string(),
            game_counter_pda: game_counter_pda.to_string(),
            gc_b64,
            counter_b64,
        })
        .mount(&devnet_rpc)
        .await;

    let mock_api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/games/cosign"))
        .and(query_param("network", "devnet"))
        .and(header("authorization", "Bearer pod-a-fresh-jwt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "signature": base64::engine::general_purpose::STANDARD.encode([3u8; 64])
        })))
        .expect(1)
        .mount(&mock_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/games/cosign"))
        .and(query_param("network", "devnet"))
        .and(header("authorization", "Bearer pod-a-new-jwt"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "signature": base64::engine::general_purpose::STANDARD.encode([4u8; 64])
        })))
        .expect(1)
        .mount(&mock_api)
        .await;

    let shared_store = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let pod_b = GameSessionManager::new_for_test(mock_api.uri(), mainnet_rpc.uri())
        .with_network_rpc_urls(Some(mainnet_rpc.uri()), devnet_rpc.uri())
        .with_test_persisted_store(Arc::clone(&shared_store));

    // (a) Fresh `Connected` pod (`jwt: ""`, `tournament_id: None`, `network: None`)
    //     adopting Pod A's persisted `Queued` match -> reconciles jwt/tournament/network
    //     and persists cleanly without bricking Pod A's Firestore doc!
    shared_store.lock().unwrap().insert(
        fresh_wallet.clone(),
        PersistedGameSession {
            wallet: fresh_wallet.clone(),
            jwt: "pod-a-fresh-jwt".into(),
            state: "queued".into(),
            game_id: None,
            tournament_id: Some(1003),
            session_id: Some("sess-fresh-adopt".into()),
            role: Some(0),
            matchup_commitment: Some("11".repeat(32)),
            commit_preimage_hex: None,
            game_ready: None,
            reveal_data: None,
            network: Some("devnet".into()),
            committed_cluster: None,
            updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
        },
    );
    let fresh_session = Arc::new(Mutex::new(GameSession {
        wallet: fresh_wallet.clone(),
        jwt: String::new(),
        state: GameSessionState::Connected,
        game_id: None,
        tournament_id: None,
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
    }));
    pod_b
        .sessions
        .write()
        .await
        .insert(fresh_wallet.clone(), Arc::clone(&fresh_session));

    let fresh_status = pod_b
        .check_match(&fresh_wallet)
        .await
        .expect("fresh Connected pod adopting persisted Queued match must succeed");
    assert_eq!(fresh_status.status, "needs_signature");
    assert_eq!(fresh_status.game_id, Some(732));
    {
        let s = fresh_session.lock().await;
        assert_eq!(s.jwt, "pod-a-fresh-jwt");
        assert_eq!(s.tournament_id, Some(1003));
        assert_eq!(s.network.as_deref(), Some("devnet"));
        assert_eq!(s.state, GameSessionState::Matched);
        assert_eq!(s.game_id, Some(732));
    }
    {
        let store = shared_store.lock().unwrap();
        let doc = store.get(&fresh_wallet).expect("persisted fresh doc");
        assert_eq!(doc.jwt, "pod-a-fresh-jwt");
        assert_eq!(doc.tournament_id, Some(1003));
        assert_eq!(doc.network.as_deref(), Some("devnet"));
        assert_eq!(doc.state, "matched");
        assert_eq!(doc.game_id, Some(732));
    }

    // (b) Stale prior-game `Connected` pod (`tournament_id: Some(1)`,
    //     `network: Some("mainnet")`, `jwt: "stale-old-jwt"`) adopting Pod A's
    //     persisted `Queued` match (`tournament_id: Some(1007)`,
    //     `network: Some("devnet")`, `jwt: "pod-a-new-jwt"`) -> persisted
    //     cluster/tournament/JWT/commitment all win!
    shared_store.lock().unwrap().insert(
        stale_wallet.clone(),
        PersistedGameSession {
            wallet: stale_wallet.clone(),
            jwt: "pod-a-new-jwt".into(),
            state: "queued".into(),
            game_id: None,
            tournament_id: Some(1007),
            session_id: Some("sess-stale-adopt".into()),
            role: Some(0),
            matchup_commitment: Some("22".repeat(32)),
            commit_preimage_hex: None,
            game_ready: None,
            reveal_data: None,
            network: Some("devnet".into()),
            committed_cluster: None,
            updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
        },
    );
    let stale_session = Arc::new(Mutex::new(GameSession {
        wallet: stale_wallet.clone(),
        jwt: "stale-old-jwt".into(),
        state: GameSessionState::Connected,
        game_id: Some(111),
        tournament_id: Some(1),
        session_id: None,
        role: None,
        chat_buffer: vec!["stale-chat".into()],
        match_found: None,
        matchup_commitment: Some("99".repeat(32)),
        commit_preimage: None,
        game_ready: Some(111),
        reveal_data: Some("88".repeat(32)),
        network: Some("mainnet".into()),
        committed_cluster: None,
    }));
    pod_b
        .sessions
        .write()
        .await
        .insert(stale_wallet.clone(), Arc::clone(&stale_session));

    let stale_status = pod_b
        .check_match(&stale_wallet)
        .await
        .expect("stale prior-game Connected pod adopting persisted Queued match must succeed");
    assert_eq!(stale_status.status, "needs_signature");
    assert_eq!(stale_status.game_id, Some(732));
    {
        let s = stale_session.lock().await;
        assert_eq!(s.jwt, "pod-a-new-jwt");
        assert_eq!(s.tournament_id, Some(1007));
        assert_eq!(s.network.as_deref(), Some("devnet"));
        assert_eq!(
            s.matchup_commitment.as_deref(),
            Some("22".repeat(32).as_str())
        );
        assert_eq!(s.game_ready, None);
        assert!(s.chat_buffer.is_empty());
        assert_eq!(s.reveal_data, None);
        assert_eq!(s.state, GameSessionState::Matched);
        assert_eq!(s.game_id, Some(732));
    }
    {
        let store = shared_store.lock().unwrap();
        let doc = store.get(&stale_wallet).expect("persisted stale doc");
        assert_eq!(doc.jwt, "pod-a-new-jwt");
        assert_eq!(doc.tournament_id, Some(1007));
        assert_eq!(doc.network.as_deref(), Some("devnet"));
        assert_eq!(
            doc.matchup_commitment.as_deref(),
            Some("22".repeat(32).as_str())
        );
        assert_eq!(doc.game_ready, None);
        assert_eq!(doc.state, "matched");
        assert_eq!(doc.game_id, Some(732));
    }

    assert!(
        mainnet_rpc.received_requests().await.unwrap().is_empty(),
        "reconciled devnet matches must never hit mainnet RPC"
    );

    // (c) Stale prior-game devnet `Connected` pod adopting a default-mainnet
    //     (`network: None`) persisted match clears stale `"devnet"` to `None`.
    let mut devnet_stale = GameSession {
        wallet: "WalletMainnetSwitch".into(),
        jwt: "old-devnet-jwt".into(),
        state: GameSessionState::Connected,
        game_id: Some(50),
        tournament_id: Some(1003),
        session_id: None,
        role: None,
        chat_buffer: Vec::new(),
        match_found: None,
        matchup_commitment: None,
        commit_preimage: None,
        game_ready: Some(50),
        reveal_data: None,
        network: Some("devnet".into()),
        committed_cluster: None,
    };
    let mainnet_persisted = PersistedGameSession {
        wallet: "WalletMainnetSwitch".into(),
        jwt: "new-mainnet-jwt".into(),
        state: "queued".into(),
        game_id: None,
        tournament_id: Some(3),
        session_id: Some("sess-mainnet".into()),
        role: Some(1),
        matchup_commitment: None,
        commit_preimage_hex: None,
        game_ready: None,
        reveal_data: None,
        network: None,
        committed_cluster: None,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    };
    assert!(adopt_persisted_match(&mut devnet_stale, &mainnet_persisted));
    assert_eq!(devnet_stale.jwt, "new-mainnet-jwt");
    assert_eq!(devnet_stale.tournament_id, Some(3));
    assert_eq!(devnet_stale.network, None);
    assert_eq!(devnet_stale.game_id, None);
    assert_eq!(devnet_stale.game_ready, None);
}

#[tokio::test]
async fn blind_audit_committed_cluster_respected_by_restore_and_get_result() {
    use base64::Engine as _;
    use solana_sdk::{signature::Keypair, signer::Signer};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    let p1 = Keypair::new();
    let p2 = Keypair::new().pubkey();
    let wallet = p1.pubkey().to_string();
    let preimage = [0xCDu8; 32];
    let (game_732_pda, _) = game_chain::pda::game_pda(732);
    let revealing_game_b64 = base64::engine::general_purpose::STANDARD.encode(
        encode_test_game_account_bytes(732, 3, &p1.pubkey(), &p2, 3), // 3 = Revealing
    );

    struct RestoreClusterRpc {
        game_732_pda: String,
        game_b64: Option<String>,
    }
    impl Respond for RestoreClusterRpc {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let method = body["method"].as_str().unwrap_or_default();
            let id = body["id"].clone();
            match method {
                "getBalance" => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "context": { "slot": 100 }, "value": 500_000_000u64 }
                })),
                "getAccountInfo" => {
                    let pubkey = body["params"][0].as_str().unwrap_or_default();
                    let data_b64 = if pubkey == self.game_732_pda {
                        self.game_b64.clone()
                    } else {
                        None
                    };
                    let value = data_b64.map(|d| {
                        serde_json::json!({
                            "data": [d, "base64"],
                            "executable": false,
                            "lamports": 2_000_000u64,
                            "owner": chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID,
                            "rentEpoch": 0u64
                        })
                    });
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "context": { "slot": 100 }, "value": value }
                    }))
                }
                _ => ResponseTemplate::new(400),
            }
        }
    }

    let mainnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(RestoreClusterRpc {
            game_732_pda: game_732_pda.to_string(),
            game_b64: Some(revealing_game_b64),
        })
        .mount(&mainnet_rpc)
        .await;

    let devnet_rpc = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(RestoreClusterRpc {
            game_732_pda: game_732_pda.to_string(),
            game_b64: None, // Game #732 does NOT exist on devnet!
        })
        .mount(&devnet_rpc)
        .await;

    let shared_store = Arc::new(std::sync::Mutex::new(HashMap::new()));
    shared_store.lock().unwrap().insert(
        wallet.clone(),
        PersistedGameSession {
            wallet: wallet.clone(),
            jwt: String::new(), // skip WS reconnect in unit test
            state: "committed".into(),
            game_id: Some(732),
            tournament_id: Some(3),
            session_id: Some("sess-committed-mainnet".into()),
            role: Some(0),
            matchup_commitment: Some("11".repeat(32)),
            commit_preimage_hex: Some(hex::encode(preimage)),
            game_ready: Some(732),
            reveal_data: None,
            // Drifted mutable `network` points to devnet, while `committed_cluster`
            // pins the actual commit cluster (`Mainnet`).
            network: Some("devnet".into()),
            committed_cluster: Some(CommittedCluster::Mainnet),
            updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
        },
    );

    let manager = GameSessionManager::new_for_test("http://127.0.0.1:9".into(), mainnet_rpc.uri())
        .with_network_rpc_urls(Some(mainnet_rpc.uri()), devnet_rpc.uri())
        .with_test_persisted_store(Arc::clone(&shared_store));

    // 1. Restore MUST check game liveness against `committed_cluster` (Mainnet),
    //    NOT `persisted.network` (devnet) — otherwise it would see None on devnet
    //    and delete the live Committed session + preimage!
    manager
        .register_wallet_with_verification(&wallet, true)
        .await
        .expect("register_wallet must restore Committed session");

    assert!(
        shared_store.lock().unwrap().contains_key(&wallet),
        "live Committed session on committed_cluster must NOT be deleted on restore"
    );
    {
        let sessions = manager.sessions.read().await;
        let restored = sessions.get(&wallet).expect("restored in-memory session");
        let s = restored.lock().await;
        assert_eq!(s.state, GameSessionState::Committed);
        assert_eq!(s.commit_preimage, Some(preimage));
        assert_eq!(s.committed_cluster, Some(CommittedCluster::Mainnet));
    }

    // 2. `get_result` MUST query `effective_reveal_network(&s)` (Mainnet),
    //    NOT drifted `s.network` (devnet).
    let res = manager
        .get_result(&wallet)
        .await
        .expect("get_result must query committed_cluster (mainnet)");
    assert_eq!(res.game_id, 732);
    assert_eq!(res.state, "Revealing");
    assert!(
        devnet_rpc.received_requests().await.unwrap().is_empty(),
        "neither restore liveness check nor get_result may query devnet when committed_cluster is Mainnet"
    );
}
