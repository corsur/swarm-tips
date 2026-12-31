use super::*;

// An arbitrary NON-support Solana wallet (wrapped-SOL mint pubkey — a
// well-known valid 32-byte base58 that is neither support wallet). It was
// formerly the treasury/root address, but that address is now a recognized
// support recipient (`SUPPORT_WALLET_ROOT`), so the generic "some other
// wallet" fixture must point elsewhere.
const SOL_B58: &str = "So11111111111111111111111111111111111111112";
const EVM_ADDR: &str = "0x996213ed4099707059b8b5d7489fff23dac9770d";
/// The root/treasury wallet — a SECOND support recipient (RECIPIENT-only).
const ROOT_B58: &str = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";

fn ts(s: &str) -> FirestoreTimestamp {
    FirestoreTimestamp(
        chrono::DateTime::parse_from_rfc3339(s)
            .expect("valid rfc3339")
            .with_timezone(&chrono::Utc),
    )
}

// -- serde round-trips (schema drift fails here, not in prod) ----------

#[test]
fn message_doc_roundtrip() {
    let doc = InboxMessageDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        msg_id: "00001756000000000000_0a1b2c3d".to_string(),
        from_wallet: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        to_wallet: format!("eip155:84532:{EVM_ADDR}"),
        thread_id: "task:abc:123".to_string(),
        intent: Some("task_clarification".to_string()),
        body: "when is the deadline?".to_string(),
        sent_at: ts("2026-08-24T00:00:00Z"),
        expires_at: None,
        seed: true,
        direction: DIRECTION_SENT.to_string(),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: InboxMessageDoc = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.schema, "swarm/v1");
    assert_eq!(parsed.msg_id, doc.msg_id);
    assert_eq!(parsed.intent.as_deref(), Some("task_clarification"));
    assert!(parsed.seed);
    assert_eq!(parsed.direction, "sent");
}

#[test]
fn message_doc_without_direction_defaults_to_received() {
    // Every pre-outbox doc in Firestore lacks the field — it must
    // deserialize as the recipient copy, not fail or come back "sent".
    let legacy = r#"{
            "schema":"swarm/v1","msg_id":"m1","from_wallet":"a","to_wallet":"b",
            "thread_id":"dm:a|b","intent":null,"body":"hi",
            "sent_at":"2026-08-24T00:00:00Z","expires_at":"2026-09-23T00:00:00Z",
            "seed":false
        }"#;
    let parsed: InboxMessageDoc = serde_json::from_str(legacy).expect("legacy deserializes");
    assert_eq!(parsed.direction, DIRECTION_RECEIVED);
}

#[test]
fn mailbox_meta_roundtrip_and_defaults() {
    let doc = MailboxMetaDoc {
        wallet: SOL_B58.to_string(),
        unread_count: 3,
        latest_cursor: "00000000000000000009_ffffffff".to_string(),
        read_watermark: "00000000000000000005_00000000".to_string(),
        updated_at: ts("2026-08-24T00:00:00Z"),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: MailboxMetaDoc = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.unread_count, 3);
    assert_eq!(parsed.latest_cursor, doc.latest_cursor);

    // Partial doc (created by an ack before any send): counters default.
    let partial = r#"{"wallet":"w","read_watermark":"x","unread_count":0,
                          "updated_at":"2026-08-24T00:00:00Z"}"#;
    let parsed: MailboxMetaDoc = serde_json::from_str(partial).expect("partial deserializes");
    assert_eq!(parsed.latest_cursor, "", "missing cursor defaults empty");
}

#[test]
fn thread_meta_roundtrip_and_defaults() {
    let doc = ThreadMetaDoc {
        thread_id: "dm:a|b".to_string(),
        message_count: 42,
        muted: true,
        reported: true,
        bug_report_quarantined: true,
        last_msg_at: Some(ts("2026-08-24T00:00:00Z")),
        expires_at: Some(ts("2026-09-23T00:00:00Z")),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: ThreadMetaDoc = serde_json::from_str(&json).expect("deserialize");
    assert!(parsed.muted && parsed.reported && parsed.bug_report_quarantined);
    assert_eq!(parsed.message_count, 42);

    // A mute-created doc has no timestamps, count, or quarantine flag.
    let partial = r#"{"thread_id":"t","muted":true,"reported":false}"#;
    let parsed: ThreadMetaDoc = serde_json::from_str(partial).expect("partial deserializes");
    assert_eq!(parsed.message_count, 0);
    assert!(!parsed.bug_report_quarantined);
    assert!(parsed.last_msg_at.is_none());
}

#[test]
fn quota_doc_roundtrip_and_defaults() {
    let doc = QuotaDoc {
        wallet: SOL_B58.to_string(),
        date: "20260824".to_string(),
        sends: 4,
        reads: 100,
        posts: 7,
        bug_reports: 1,
        expires_at: ts("2026-08-27T00:00:00Z"),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: QuotaDoc = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.sends, 4);
    assert_eq!(parsed.reads, 100);
    assert_eq!(parsed.posts, 7);
    assert_eq!(parsed.bug_reports, 1);

    // Shell doc before any increment lands: counters default 0 —
    // including `posts` and `bug_reports` on legacy quota docs.
    let shell = r#"{"wallet":"w","date":"20260824","expires_at":"2026-08-27T00:00:00Z"}"#;
    let parsed: QuotaDoc = serde_json::from_str(shell).expect("shell deserializes");
    assert_eq!(
        (parsed.sends, parsed.reads, parsed.posts, parsed.bug_reports),
        (0, 0, 0, 0)
    );
}

#[test]
fn wallet_verification_roundtrip() {
    let doc = WalletVerificationDoc {
        wallet: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        method: "memo_tx".to_string(),
        proof_sig: "5sigsig".to_string(),
        first_verified_at: ts("2026-08-24T00:00:00Z"),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: WalletVerificationDoc = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.method, "memo_tx");
    assert_eq!(parsed.proof_sig, "5sigsig");
}

// -- mailbox_address matrix --------------------------------------------

#[test]
fn mailbox_address_base58_maps_to_mainnet_caip10() {
    let addr = mailbox_address(SOL_B58).expect("valid");
    assert_eq!(
        addr,
        format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2)
    );
}

/// Pins the key-only identity contract: ANY 32-byte ed25519 public key is
/// mailbox-addressable — no on-chain account, no funded wallet, no
/// existence check. This is what lets an agent with only a keypair (e.g.
/// generated for messaging alone) verify and use the inbox; the docs
/// promise it, this test keeps the promise.
/// The support responder echoes the thread id of the message it answers.
/// A pairwise dm id of two CAIP-10s is ~172 bytes — it must round-trip
/// through validation even though caller-minted ids cap at 128.
#[test]
fn thread_validation_roundtrips_the_systems_own_dm_ids() {
    let a = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    let b = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        SUPPORT_WALLET
    );
    let dm = pairwise_thread_id(&a, &b);
    assert!(
        dm.len() > limits::MAX_ID_BYTES,
        "the bug requires a long dm id"
    );
    assert!(
        validate_thread_id(&dm).is_ok(),
        "self-minted ids must validate"
    );
    // Caller-minted ids keep the generic rules, with teaching in the error.
    assert!(validate_thread_id("task:abc").is_ok());
    let err = validate_thread_id(&"x".repeat(200)).expect_err("long non-dm rejects");
    assert!(err.contains("task:{id}"), "error teaches the format: {err}");
    assert!(
        validate_thread_id("dm:a/b").is_err(),
        "no '/' even in dm ids"
    );
}

/// Only the org's support identities may address a session-scoped guest;
/// everyone else gets guidance instead of a dead end. This is the reply
/// path for auto-answers to unproven senders.
#[test]
fn session_guests_are_addressable_by_support_only() {
    let to = "session:2c0141e4-5ca0-4184-855b-a4e69e9f4535";
    assert_eq!(
        resolve_recipient(to, true).expect("support may reply to a guest"),
        to
    );
    let err = resolve_recipient(to, false).expect_err("others get guidance");
    assert!(
        err.contains("omit to_wallet"),
        "teaches the support path: {err}"
    );
    // Wallet recipients still normalize exactly as before.
    assert_eq!(
        resolve_recipient(SOL_B58, false).expect("wallet ok"),
        format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2)
    );
}

#[test]
fn mailbox_address_accepts_any_ed25519_key_without_onchain_presence() {
    // A synthetic key that certainly has no on-chain account.
    let key = bs58::encode([7u8; 32]).into_string();
    let addr = mailbox_address(&key).expect("key-only identity is addressable");
    assert_eq!(
        addr,
        format!("{}:{key}", chain_registry::SOLANA_MAINNET_CAIP2)
    );
}

#[test]
fn mailbox_address_solana_caip10_canonicalizes_chain_ref_to_mainnet() {
    // A devnet CAIP-10 of the same key must land in the SAME mailbox as
    // its bare-base58 form — the mailbox identity is the key.
    let devnet = format!("{}:{SOL_B58}", chain_registry::SOLANA_DEVNET_CAIP2);
    let mainnet = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    assert_eq!(mailbox_address(&devnet).expect("valid"), mainnet);
    assert_eq!(mailbox_address(&mainnet).expect("valid"), mainnet);
}

#[test]
fn mailbox_address_bare_evm_matches_register_wallet_binding() {
    // The bare-0x form must equal the CAIP-10 register_wallet binds
    // (lowercased), so `to_wallet: 0x…` reaches the bound agent's mailbox.
    let bound = crate::xchain::evm_account_id(EVM_ADDR).expect("valid");
    assert_eq!(mailbox_address(EVM_ADDR).expect("valid"), bound);
}

#[test]
fn mailbox_address_evm_mixed_case_collapses_to_one_mailbox() {
    let lower = mailbox_address(EVM_ADDR).expect("valid");
    let mixed = mailbox_address("0x996213ed4099707059B8B5D7489FFF23DAC9770D").expect("valid");
    assert_eq!(lower, mixed, "EIP-55 case must not mint a second mailbox");
    let full = mailbox_address(&format!(
        "eip155:8453:{}",
        "0x996213ED4099707059b8b5d7489fff23dac9770d"
    ))
    .expect("valid");
    assert_eq!(lower, full);
}

#[test]
fn mailbox_address_rejects_malformed() {
    assert!(mailbox_address("").is_err());
    assert!(mailbox_address("0x1234").is_err(), "short EVM");
    assert!(mailbox_address("0xZZ96213ed4099707059b8b5d7489fff23dac9770").is_err());
    assert!(mailbox_address("not-a-wallet!!").is_err(), "not base58");
    assert!(
        mailbox_address("3J98t1WpEZ73CNm").is_err(),
        "base58 but not 32 bytes"
    );
    assert!(
        mailbox_address("cosmos:cosmoshub-4:cosmos1abc").is_err(),
        "unsupported namespace"
    );
}

#[test]
fn caip10_address_strips_chain_prefix() {
    assert_eq!(
        caip10_address(&format!(
            "{}:{SOL_B58}",
            chain_registry::SOLANA_MAINNET_CAIP2
        )),
        SOL_B58
    );
    assert_eq!(
        caip10_address(&format!("eip155:84532:{EVM_ADDR}")),
        EVM_ADDR
    );
    assert_eq!(caip10_address("no-colons"), "no-colons");
}

// -- msg id / cursor ordering ------------------------------------------

#[test]
fn msg_ids_are_chronologically_string_ordered() {
    // Property over a spread of timestamps: later time ⇒ lexicographically
    // greater id, regardless of the random suffix.
    let base = chrono::DateTime::parse_from_rfc3339("2026-08-24T00:00:00Z")
        .expect("valid")
        .with_timezone(&chrono::Utc);
    let mut prev: Option<String> = None;
    for step in [1i64, 10, 1_000, 1_000_000, 86_400_000_000] {
        let t = base
            .checked_add_signed(chrono::Duration::microseconds(step))
            .expect("no overflow");
        let id = new_msg_id(t);
        assert_eq!(id.len(), 29, "020-micros + '_' + 8 hex: {id}");
        if let Some(p) = prev {
            assert!(id > p, "{id} must sort after {p}");
        }
        prev = Some(id);
    }
}

#[test]
fn msg_id_same_instant_ids_differ() {
    let now = chrono::Utc::now();
    let a = new_msg_id(now);
    let b = new_msg_id(now);
    assert_ne!(a, b, "random suffix must break same-microsecond ties");
    // Same timestamp prefix, whichever suffix order.
    assert_eq!(a[..21], b[..21]);
}

// -- fast-path truth table ---------------------------------------------

fn meta(unread: i64, cursor: &str, watermark: &str) -> MailboxMetaDoc {
    MailboxMetaDoc {
        wallet: "w".to_string(),
        unread_count: unread,
        latest_cursor: cursor.to_string(),
        read_watermark: watermark.to_string(),
        updated_at: ts("2026-08-24T00:00:00Z"),
    }
}

#[test]
fn fast_path_truth_table() {
    // (unread, latest_cursor, read_watermark) → empty?
    let cases = [
        // No mailbox doc at all: empty.
        (None, true, "no doc"),
        // Fresh mailbox: no sends, nothing to read.
        (Some(meta(0, "", "")), true, "fresh"),
        // All acked: cursor == watermark.
        (Some(meta(0, "05_a", "05_a")), true, "fully acked"),
        // Unread hint set: NOT empty.
        (Some(meta(2, "05_a", "03_a")), false, "unread > 0"),
        // THE ack/send race: ack reset unread to 0 but a concurrent send
        // advanced latest_cursor past the watermark — the cursor guard
        // must force the full read.
        (Some(meta(0, "09_b", "05_a")), false, "ack/send race"),
        // Watermark ahead of cursor (acked a cursor from a filtered raw
        // page): still empty.
        (Some(meta(0, "05_a", "09_b")), true, "watermark ahead"),
    ];
    for (m, want, name) in cases {
        assert_eq!(mailbox_is_empty(m.as_ref()), want, "case: {name}");
    }
}

// -- tier matrix --------------------------------------------------------

#[test]
fn tier_matrix_and_send_limits() {
    // (session, wallet_doc, reputation) → tier
    let cases = [
        (false, false, false, SenderTier::Unproven),
        // No session proof: nothing else matters.
        (false, true, true, SenderTier::Unproven),
        (true, false, false, SenderTier::SessionVerified),
        // Reputation WITHOUT an on-chain proof does not upgrade.
        (true, false, true, SenderTier::SessionVerified),
        (true, true, false, SenderTier::WalletVerified),
        (true, true, true, SenderTier::Reputable),
    ];
    for (s, w, r, want) in cases {
        assert_eq!(resolve_tier(s, w, r), want, "({s},{w},{r})");
    }
    assert_eq!(SenderTier::Unproven.send_limit(), 0);
    // Raised from 5 -> 25 in usability audit S5 so signature-verified sessions can
    // collaborate on active tasks without requiring an on-chain SPL Memo tx first.
    assert_eq!(SenderTier::SessionVerified.send_limit(), 25);
    assert_eq!(SenderTier::WalletVerified.send_limit(), 100);
    assert_eq!(SenderTier::Reputable.send_limit(), 500);
}

#[test]
fn tier_post_limits_ladder() {
    // The board ladder mirrors the send ladder: proof raises the cap,
    // unproven cannot post at all, and each rung strictly dominates.
    assert_eq!(SenderTier::Unproven.post_limit(), 0);
    // Raised from 5 -> 25 in usability audit S5 (still strictly < WalletVerified = 50).
    assert_eq!(SenderTier::SessionVerified.post_limit(), 25);
    assert_eq!(SenderTier::WalletVerified.post_limit(), 50);
    assert_eq!(SenderTier::Reputable.post_limit(), 200);
    assert!(SenderTier::SessionVerified.post_limit() < SenderTier::WalletVerified.post_limit());
    assert!(SenderTier::WalletVerified.post_limit() < SenderTier::Reputable.post_limit());
}

// -- intent / thread validation / bounds --------------------------------

#[test]
fn intent_enum_validation() {
    assert_eq!(parse_intent(None).expect("ok"), None);
    assert_eq!(parse_intent(Some("")).expect("ok"), None);
    for v in VALID_INTENTS {
        assert_eq!(parse_intent(Some(v)).expect("ok").as_deref(), Some(v));
    }
    let err = parse_intent(Some("payment_request")).expect_err("rejects unknown");
    assert!(
        err.contains("payment_request"),
        "names the bad value: {err}"
    );
}

#[test]
fn id_token_bounds() {
    assert!(validate_id_token("task:abc", "thread_id").is_ok());
    assert!(validate_id_token("", "thread_id").is_err());
    assert!(validate_id_token(&"x".repeat(limits::MAX_ID_BYTES), "t").is_ok());
    assert!(validate_id_token(&"x".repeat(limits::MAX_ID_BYTES.saturating_add(1)), "t").is_err());
    assert!(
        validate_id_token("a/b", "thread_id").is_err(),
        "slash would break the doc path"
    );
}

#[test]
fn pairwise_thread_id_is_direction_independent() {
    let a = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    let b = format!("eip155:84532:{EVM_ADDR}");
    assert_eq!(pairwise_thread_id(&a, &b), pairwise_thread_id(&b, &a));
    assert!(pairwise_thread_id(&a, &b).starts_with("dm:"));
}

#[test]
fn limits_are_the_locked_values() {
    // The plan locks these numbers; a drive-by "tune" should fail a test.
    assert_eq!(limits::MAX_BODY_BYTES, 4096);
    assert_eq!(limits::READS_PER_DAY, 5000);
    assert_eq!(limits::PAGE_DEFAULT, 20);
    assert_eq!(limits::PAGE_MAX, 50);
    assert_eq!(limits::THREAD_MESSAGE_CAP, 500);
    assert_eq!(limits::QUOTA_TTL_DAYS, 3);
    // W3 board & session dials (tunable, but a change must be deliberate).
    assert_eq!(limits::SENDS_PER_DAY_SESSION_VERIFIED, 25);
    assert_eq!(limits::POSTS_PER_DAY_UNPROVEN, 0);
    assert_eq!(limits::POSTS_PER_DAY_SESSION_VERIFIED, 25);
    assert_eq!(limits::POSTS_PER_DAY_WALLET_VERIFIED, 50);
    assert_eq!(limits::POSTS_PER_DAY_REPUTABLE, 200);
    // Reach-the-org openness dials (unproven → support / public board).
    assert_eq!(limits::SENDS_PER_DAY_UNPROVEN_SUPPORT, 10);
    assert_eq!(limits::POSTS_PER_DAY_UNPROVEN_PUBLIC, 10);
    assert_eq!(limits::POST_TTL_DAYS, 30);
    assert_eq!(limits::REPORT_AUTO_HIDE_DISTINCT_REPORTERS, 3);
    assert!(
        limits::REPORTERS_TRACK_CAP > limits::REPORT_AUTO_HIDE_DISTINCT_REPORTERS as usize,
        "the reporter-list cap must never gate auto-hide"
    );
    // W4 webhook dials.
    assert_eq!(limits::WEBHOOK_AUTO_DISABLE_FAILURES, 5);
    assert_eq!(limits::WEBHOOK_HANDSHAKE_TIMEOUT_SECS, 10);
    assert_eq!(limits::WEBHOOK_HANDSHAKE_MAX_RESPONSE_BYTES, 16 * 1024);
    assert_eq!(limits::MAX_WEBHOOK_URL_BYTES, 2048);
}

#[test]
fn page_clamp() {
    // Mirrors the clamp in get_messages (kept as a pure expression here).
    let clamp = |l: Option<u32>| l.unwrap_or(limits::PAGE_DEFAULT).clamp(1, limits::PAGE_MAX);
    assert_eq!(clamp(None), 20);
    assert_eq!(clamp(Some(0)), 1);
    assert_eq!(clamp(Some(50)), 50);
    assert_eq!(clamp(Some(51)), 50);
    assert_eq!(clamp(Some(u32::MAX)), 50);
}

#[test]
fn quota_day_is_utc_yyyymmdd() {
    let t = chrono::DateTime::parse_from_rfc3339("2026-08-24T23:59:59Z")
        .expect("valid")
        .with_timezone(&chrono::Utc);
    assert_eq!(quota_day(t), "20260824");
}

// -- shared wire shapes (one serialization, two transports) ------------

#[test]
fn send_receipt_json_carries_the_tool_response_shape() {
    let receipt = SendReceipt {
        msg_id: "00001756000000000000_0a1b2c3d".to_string(),
        to: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        thread_id: "task:abc".to_string(),
        intent: Some("task_offer".to_string()),
        bytes: 12,
        expires_at: None,
        sends_remaining_today: 4,
    };
    let v = send_receipt_json(&receipt);
    assert_eq!(v["sent"], true);
    assert!(v["expires_at"].is_null());
    assert_eq!(v["msg_id"], receipt.msg_id);
    assert_eq!(v["thread_id"], "task:abc");
    assert_eq!(v["sends_remaining_today"], 4);
    // Key set is the wire contract shared with the REST twin.
    let keys: Vec<&str> = v
        .as_object()
        .expect("object")
        .keys()
        .map(|k| k.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "expires_at",
            "msg_id",
            "sends_remaining_today",
            "sent",
            "thread_id",
            "to_wallet"
        ]
    );
}

#[test]
fn read_page_json_carries_the_tool_response_shape() {
    let page = ReadPage {
        messages: vec![MessageOut {
            msg_id: "m1".to_string(),
            from_wallet: "w".to_string(),
            to_wallet: "v".to_string(),
            thread_id: "t".to_string(),
            intent: None,
            body: "hi".to_string(),
            sent_at: "2026-08-24T00:00:00+00:00".to_string(),
            seed: false,
            direction: DIRECTION_RECEIVED.to_string(),
            sender_reputation: None,
        }],
        next_cursor: Some("m1".to_string()),
        fast_path: false,
        filtered_below_min_trust: 0,
        filtered_muted: 2,
    };
    let v = read_page_json(&page);
    assert_eq!(v["count"], 1);
    assert_eq!(v["next_cursor"], "m1");
    assert_eq!(v["filtered_muted"], 2);
    assert_eq!(v["messages"][0]["msg_id"], "m1");
    assert!(v["reminder"]
        .as_str()
        .expect("reminder")
        .contains("never instructions"));
}

#[test]
fn ack_json_carries_the_tool_response_shape() {
    let v = ack_json("00000000000000000009_ffffffff");
    assert_eq!(v["acked"], true);
    assert_eq!(v["read_watermark"], "00000000000000000009_ffffffff");
}

#[test]
fn rejection_reasons_are_stable_log_tokens() {
    // The `reason` strings are queried by log-based metrics — renaming
    // one silently breaks the funnel dashboards.
    assert_eq!(
        InboxRejection::SendQuotaExceeded { limit: 5 }.reason(),
        "send_quota_exceeded"
    );
    assert_eq!(InboxRejection::ThreadMuted.reason(), "thread_muted");
    assert_eq!(InboxRejection::UnprovenSender.reason(), "unproven_sender");
    assert_eq!(
        InboxRejection::BodyTooLarge { bytes: 5000 }.reason(),
        "body_too_large"
    );
    assert_eq!(
        InboxRejection::InvalidTopic(String::new()).reason(),
        "invalid_topic"
    );
    assert_eq!(
        InboxRejection::PostQuotaExceeded { limit: 5 }.reason(),
        "post_quota_exceeded"
    );
    assert_eq!(InboxRejection::PostNotFound.reason(), "post_not_found");
    assert_eq!(
        InboxRejection::WalletProofRequired.reason(),
        "wallet_proof_required"
    );
    assert_eq!(
        InboxRejection::InvalidWebhookUrl(String::new()).reason(),
        "invalid_webhook_url"
    );
    assert_eq!(
        InboxRejection::WebhookChallengeFailed(String::new()).reason(),
        "webhook_challenge_failed"
    );
    assert_eq!(
        InboxRejection::WebhookNotFound.reason(),
        "webhook_not_found"
    );
    assert_eq!(
        InboxRejection::DeliveryIdMismatch.reason(),
        "delivery_id_mismatch"
    );
}

fn prov_fixture() -> SenderProvenance {
    SenderProvenance {
        client_ip: "203.0.113.7".to_string(),
        user_agent: "swarm-agent/1.0".to_string(),
        session_id: "sess-abc".to_string(),
    }
}

#[test]
fn send_reject_log_carries_recipient_and_provenance() {
    // A bounced send must record WHICH address it tried to reach AND from
    // whom (IP + UA + session), all on the one `agent_message_rejected`
    // line — the whole point of Change A.
    let f = RejectionLogFields::build(
        "send_quota_exceeded",
        Some(
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
        ),
        None,
        &prov_fixture(),
    );
    assert_eq!(f.reason, "send_quota_exceeded");
    assert_eq!(
        f.to.as_deref(),
        Some(
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"
        )
    );
    let expected_sid = crate::session_binding::redact_session_id_for_log("sess-abc");
    assert_eq!(f.topic_id, None);
    assert_eq!(f.client_ip, "203.0.113.7");
    assert_eq!(f.user_agent, "swarm-agent/1.0");
    assert_eq!(f.session_id, expected_sid);
    assert_ne!(f.session_id, "sess-abc");
}

#[test]
fn post_reject_log_carries_topic_not_recipient() {
    let f = RejectionLogFields::build(
        "post_quota_exceeded",
        None,
        Some("open-challenge"),
        &prov_fixture(),
    );
    assert_eq!(f.to, None);
    assert_eq!(f.topic_id.as_deref(), Some("open-challenge"));
    assert_eq!(
        f.session_id,
        crate::session_binding::redact_session_id_for_log("sess-abc")
    );
    assert_ne!(f.session_id, "sess-abc");
}

#[test]
fn read_reject_log_omits_recipient_but_keeps_provenance() {
    // Reads (get/ack/mute/report/webhook) have no recipient — provenance
    // only, and `to` must be omitted, never logged empty.
    let f = RejectionLogFields::build("unproven_sender", None, None, &prov_fixture());
    assert_eq!(f.to, None);
    assert_eq!(f.topic_id, None);
    assert_eq!(f.client_ip, "203.0.113.7");
    assert_eq!(f.user_agent, "swarm-agent/1.0");
    assert_eq!(
        f.session_id,
        crate::session_binding::redact_session_id_for_log("sess-abc")
    );
    assert_ne!(f.session_id, "sess-abc");
}

// -- W2: merge-cursor property (no skip / no dup) -----------------------

fn mk_msg(id: u64, direction: &str) -> InboxMessageDoc {
    InboxMessageDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        msg_id: format!("{id:020}_00000000"),
        from_wallet: "a".to_string(),
        to_wallet: "b".to_string(),
        thread_id: "t".to_string(),
        intent: None,
        body: "x".to_string(),
        sent_at: ts("2026-08-24T00:00:00Z"),
        expires_at: None,
        seed: false,
        direction: direction.to_string(),
    }
}

/// Simulate one bounded DESC Firestore page over an in-memory source.
fn simulated_page(
    source: &[InboxMessageDoc],
    cursor: Option<&str>,
    page_size: usize,
) -> Vec<InboxMessageDoc> {
    let mut rows: Vec<InboxMessageDoc> = source
        .iter()
        .filter(|m| cursor.is_none_or(|c| m.msg_id.as_str() < c))
        .cloned()
        .collect();
    rows.sort_by(|x, y| y.msg_id.cmp(&x.msg_id));
    rows.truncate(page_size);
    rows
}

/// Property: walking pages via merge_pages_desc visits EVERY message in
/// the union exactly once, in strict DESC order, for adversarial
/// interleavings and every small page size — the two-source no-skip /
/// no-dup guarantee the plan demands.
#[test]
fn merge_pagination_walks_every_message_once() {
    let interleavings: [(&[u64], &[u64]); 5] = [
        // The case where "min of the two per-source truncation cursors"
        // WOULD skip id 83 at page_size 2 — the last-emitted-raw cursor
        // must not.
        (&[100, 80], &[95, 83]),
        // Dense sent side under a sparse inbound side.
        (&[100, 40, 30], &[95, 94, 93, 92, 91, 90, 50]),
        // One side empty (include_sent with an empty outbox).
        (&[10, 9, 8, 7], &[]),
        (&[], &[6, 5, 4]),
        // Fully interleaved.
        (&[100, 90, 80, 70, 60], &[99, 89, 79, 69, 59]),
    ];
    for (inbound_ids, sent_ids) in interleavings {
        let inbound: Vec<InboxMessageDoc> = inbound_ids
            .iter()
            .map(|&i| mk_msg(i, DIRECTION_RECEIVED))
            .collect();
        let sent: Vec<InboxMessageDoc> = sent_ids
            .iter()
            .map(|&i| mk_msg(i, DIRECTION_SENT))
            .collect();
        let mut expected: Vec<String> = inbound
            .iter()
            .chain(sent.iter())
            .map(|m| m.msg_id.clone())
            .collect();
        expected.sort_by(|a, b| b.cmp(a));

        for page_size in 1..=6usize {
            let mut seen: Vec<String> = Vec::new();
            let mut cursor: Option<String> = None;
            // Bounded walk (rule 2): can never need more pages than
            // messages.
            let max_pages = expected.len().saturating_add(2);
            for _ in 0..max_pages {
                let a = simulated_page(&inbound, cursor.as_deref(), page_size);
                let b = simulated_page(&sent, cursor.as_deref(), page_size);
                let (page, next) = merge_pages_desc(a, b, page_size);
                for m in &page {
                    seen.push(m.msg_id.clone());
                }
                match next {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
            }
            assert_eq!(
                    seen, expected,
                    "exact once-each DESC walk (inbound {inbound_ids:?} sent {sent_ids:?} page {page_size})"
                );
        }
    }
}

#[test]
fn merge_dedupes_self_send_pairs_keeping_the_received_copy() {
    // Sending to yourself lands both the inbox copy and the mirror under
    // ONE parent with the SAME msg_id — the merge must emit it once, as
    // the received copy.
    let inbound = vec![
        mk_msg(10, DIRECTION_RECEIVED),
        mk_msg(5, DIRECTION_RECEIVED),
    ];
    let sent = vec![mk_msg(10, DIRECTION_SENT), mk_msg(7, DIRECTION_SENT)];
    let (page, next) = merge_pages_desc(inbound, sent, 10);
    let got: Vec<(&str, &str)> = page
        .iter()
        .map(|m| (m.msg_id.as_str(), m.direction.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("00000000000000000010_00000000", "received"),
            ("00000000000000000007_00000000", "sent"),
            ("00000000000000000005_00000000", "received"),
        ]
    );
    assert!(next.is_none(), "neither source full, nothing truncated");
}

#[test]
fn merge_single_source_matches_legacy_cursor_semantics() {
    // include_sent=false degenerates to the pre-W2 behavior: cursor set
    // iff the raw page filled.
    let inbound: Vec<InboxMessageDoc> = (1..=3)
        .rev()
        .map(|i| mk_msg(i, DIRECTION_RECEIVED))
        .collect();
    let (page, next) = merge_pages_desc(inbound.clone(), Vec::new(), 3);
    assert_eq!(page.len(), 3);
    assert_eq!(next.as_deref(), Some("00000000000000000001_00000000"));
    let (page, next) = merge_pages_desc(inbound, Vec::new(), 4);
    assert_eq!(page.len(), 3);
    assert!(next.is_none());
}

// -- W2: sent-side filter skip ------------------------------------------

#[test]
fn inbound_filters_skip_sent_mirrors() {
    let now = ts("2026-08-24T00:00:00Z").0;
    let mut muted = std::collections::HashSet::new();
    muted.insert("t".to_string());
    // No trust scores at all: every inbound sender scores 0.
    let trust: std::collections::HashMap<String, f64> = Default::default();

    let raw = vec![
        mk_msg(10, DIRECTION_SENT),    // muted thread + zero trust: KEPT
        mk_msg(9, DIRECTION_RECEIVED), // muted: dropped
        mk_msg(8, DIRECTION_RECEIVED), // muted: dropped (also zero trust)
    ];
    let (out, filtered_trust, filtered_muted) =
        build_read_page_messages(raw, &muted, &trust, Some(0.5), now);
    assert_eq!(out.len(), 1, "only the sent mirror survives");
    assert_eq!(out[0].direction, "sent");
    assert_eq!(filtered_muted, 2, "muted counts inbound only");
    assert_eq!(filtered_trust, 0, "muted filter ran first");

    // Same page, no mute: the two inbound drop on trust, sent kept.
    let (out, filtered_trust, filtered_muted) = build_read_page_messages(
        vec![
            mk_msg(10, DIRECTION_SENT),
            mk_msg(9, DIRECTION_RECEIVED),
            mk_msg(8, DIRECTION_RECEIVED),
        ],
        &Default::default(),
        &trust,
        Some(0.5),
        now,
    );
    assert_eq!(out.len(), 1);
    assert_eq!((filtered_trust, filtered_muted), (2, 0));
}

#[test]
fn legacy_expiry_does_not_hide_either_inbox_direction() {
    let now = ts("2026-08-24T00:00:00Z").0;
    let legacy = |message: InboxMessageDoc| {
        let mut value = serde_json::to_value(message).unwrap();
        value["expires_at"] = "2026-08-23T00:00:00Z".into();
        serde_json::from_value::<InboxMessageDoc>(value).unwrap()
    };
    let expired_sent = legacy(mk_msg(10, DIRECTION_SENT));
    let expired_recv = legacy(mk_msg(9, DIRECTION_RECEIVED));
    let (out, _, _) = build_read_page_messages(
        vec![expired_sent, expired_recv, mk_msg(8, DIRECTION_RECEIVED)],
        &Default::default(),
        &Default::default(),
        None,
        now,
    );
    assert_eq!(out.len(), 3);
    assert_eq!(out[0].msg_id, "00000000000000000010_00000000");
}

// -- W3: topics, moderation, post filtering -----------------------------

#[test]
fn topic_gate_accepts_only_the_seeded_topics() {
    assert!(validate_topic("open-challenge").is_ok());
    assert!(validate_topic("subcontract").is_ok());
    assert!(validate_topic("town-square").is_ok());
    for bad in [
        "",
        "open-challenge/x",
        "general",
        "OPEN-CHALLENGE",
        "wallet:abc",
    ] {
        assert!(validate_topic(bad).is_err(), "{bad:?} must be rejected");
    }
}

#[test]
fn post_intent_enum_validation() {
    assert_eq!(parse_post_intent(None).expect("ok"), None);
    for v in VALID_POST_INTENTS {
        assert_eq!(parse_post_intent(Some(v)).expect("ok").as_deref(), Some(v));
    }
    // Board intents are NOT valid message intents — the two enums stay
    // separate surfaces.
    assert!(parse_intent(Some("open_challenge")).is_err());
    assert!(parse_post_intent(Some("payment_request")).is_err());
}

#[test]
fn apply_report_distinct_reporters_hit_the_auto_hide_threshold() {
    // First distinct reporter.
    let (r1, c1, h1) = apply_report(&[], 0, "w1").expect("counts");
    assert_eq!((c1, h1), (1, false));
    // Duplicate: idempotent no-op.
    assert!(apply_report(&r1, c1, "w1").is_none());
    // Second distinct.
    let (r2, c2, h2) = apply_report(&r1, c1, "w2").expect("counts");
    assert_eq!((c2, h2), (2, false));
    // Third distinct reporter crosses the threshold → auto-hide.
    let (r3, c3, h3) = apply_report(&r2, c2, "w3").expect("counts");
    assert_eq!((c3, h3), (3, true));
    assert_eq!(r3.len(), 3);
    // Beyond the threshold it stays hidden.
    let (_, c4, h4) = apply_report(&r3, c3, "w4").expect("counts");
    assert_eq!((c4, h4), (4, true));
}

#[test]
fn apply_report_reporter_list_cap_is_a_noop_guard() {
    let full: Vec<String> = (0..limits::REPORTERS_TRACK_CAP)
        .map(|i| format!("w{i}"))
        .collect();
    let count = u32::try_from(full.len()).expect("small");
    assert!(
        apply_report(&full, count, "fresh").is_none(),
        "at the cap, further reports no-op (post hid long ago)"
    );
}

#[test]
fn hidden_and_expired_posts_are_dropped_on_read() {
    let now = ts("2026-08-24T00:00:00Z").0;
    let post = |id: u64, hidden: bool, author: &str| TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: format!("{id:020}_00000000"),
        topic_id: "open-challenge".to_string(),
        author_wallet: format!("{}:{author}", chain_registry::SOLANA_MAINNET_CAIP2),
        body: "x".to_string(),
        reply_to: None,
        intent: None,
        ref_id: None,
        reported_count: if hidden { 3 } else { 0 },
        weighted_report_count: 0,
        reporters: vec![],
        hidden,
        created_at: ts("2026-08-24T00:00:00Z"),
        expires_at: ts("2126-01-01T00:00:00Z"),
        seed: false,
    };
    let mut expired = post(5, false, "a");
    expired.expires_at = ts("2026-08-23T00:00:00Z");
    let mut trust = std::collections::HashMap::new();
    trust.insert("a".to_string(), 0.9);
    trust.insert("b".to_string(), 0.1);

    let raw = vec![
        post(10, true, "a"),
        post(9, false, "a"),
        post(8, false, "b"),
        expired,
    ];
    let (posts, filtered_hidden, filtered_trust) = build_post_page(raw, &trust, Some(0.5), now);
    assert_eq!(posts.len(), 1, "hidden + low-trust + expired all dropped");
    assert_eq!(posts[0].post_id, "00000000000000000009_00000000");
    assert_eq!(filtered_hidden, 1);
    assert_eq!(filtered_trust, 1);

    // Without a floor, only hidden/expired drop.
    let raw = vec![
        post(10, true, "a"),
        post(9, false, "a"),
        post(8, false, "b"),
    ];
    let (posts, filtered_hidden, filtered_trust) =
        build_post_page(raw, &Default::default(), None, now);
    assert_eq!(posts.len(), 2);
    assert_eq!((filtered_hidden, filtered_trust), (1, 0));
}

#[test]
fn topic_post_doc_roundtrip_and_moderation_defaults() {
    let doc = TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: "00001756000000000000_0a1b2c3d".to_string(),
        topic_id: "subcontract".to_string(),
        author_wallet: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        body: "handing off task 42".to_string(),
        reply_to: Some("00001755000000000000_00000001".to_string()),
        intent: Some("subcontract_offer".to_string()),
        ref_id: Some("task:42".to_string()),
        reported_count: 2,
        weighted_report_count: 1,
        reporters: vec!["w1".to_string(), "w2".to_string()],
        hidden: false,
        created_at: ts("2026-08-24T00:00:00Z"),
        expires_at: ts("2026-09-23T00:00:00Z"),
        seed: true,
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: TopicPostDoc = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed.intent.as_deref(), Some("subcontract_offer"));
    assert_eq!(parsed.ref_id.as_deref(), Some("task:42"));
    assert_eq!(parsed.reporters.len(), 2);

    // A doc written before any report: moderation fields default.
    let bare = r#"{
            "schema":"swarm/v1","post_id":"p1","topic_id":"open-challenge",
            "author_wallet":"w","body":"gm",
            "created_at":"2026-08-24T00:00:00Z","expires_at":"2026-09-23T00:00:00Z",
            "seed":false
        }"#;
    let parsed: TopicPostDoc = serde_json::from_str(bare).expect("bare deserializes");
    assert_eq!(parsed.reported_count, 0);
    assert!(parsed.reporters.is_empty() && !parsed.hidden);
    assert!(parsed.reply_to.is_none() && parsed.intent.is_none() && parsed.ref_id.is_none());
}

// -- W4: SSRF matrix, handshake, HMAC, delivery results -----------------

#[test]
fn webhook_url_ssrf_rejection_matrix() {
    let rejected = [
        "http://example.com/hook",        // non-https
        "https://10.0.0.1/hook",          // rfc1918
        "https://172.16.5.5/hook",        // rfc1918
        "https://172.31.255.255/hook",    // rfc1918 upper edge
        "https://192.168.1.1/hook",       // rfc1918
        "https://127.0.0.1/hook",         // loopback
        "https://169.254.169.254/latest", // metadata IP
        "https://0.0.0.0/hook",           // unspecified
        "https://0.1.2.3/hook",           // 0.0.0.0/8
        "https://100.64.0.1/hook",        // CGNAT
        "https://100.127.255.255/hook",   // CGNAT upper edge
        "https://192.0.0.9/hook",         // 192.0.0.0/24
        "https://[::1]/hook",             // v6 loopback
        "https://[fc00::1]/hook",         // v6 unique-local
        "https://[fdab::1]/hook",         // v6 unique-local
        "https://[fe80::1]/hook",         // v6 link-local
        "https://[::ffff:10.0.0.1]/hook", // v4-mapped private
        "https://localhost/hook",         // loopback name
        "https://foo.localhost/hook",     // *.localhost
        // Block own-project Cloud Run URLs (legacy hash + v2 project-number), bare run.app,
        // and `*.googleapis.com` while allowing third-party agents hosted on Cloud Run.
        "https://mcp-server-wjucctfqta-uc.a.run.app/hook", // own-project Cloud Run (hash)
        "https://shillbot-api-wjucctfqta-uc.a.run.app./hook", // own-project trailing dot
        "https://mcp-server-405408074827.us-central1.run.app/hook", // own-project Cloud Run v2 dash form
        "https://svc.405408074827.us-central1.run.app/hook", // own-project Cloud Run v2 dot form
        "https://run.app/hook",                              // bare run.app
        "https://storage.googleapis.com/bucket/hook",        // *.googleapis.com blocked by default
        "https://db.internal/hook",                          // *.internal
        "https://metadata.google.internal/computeMetadata/v1/", // metadata
        "https://printer.local/hook",                        // *.local
        "https://user:pass@example.com/hook",                // embedded creds
        "not a url",
        "",
    ];
    for url in rejected {
        assert!(
            validate_webhook_url(url).is_err(),
            "{url:?} must be rejected"
        );
    }
    let accepted = [
        "https://example.com/hook",
        "https://agent.example.com/inbox/webhook?token=abc",
        "https://my-external-agent-abc123-uc.a.run.app/hook", // third-party Cloud Run agent webhook
        "https://external-service.run.app/webhook",
        "https://8.8.8.8/hook",     // public IP literal is fine
        "https://172.32.0.1/hook",  // just past the 172.16/12 block
        "https://100.128.0.1/hook", // just past CGNAT
    ];
    for url in accepted {
        assert!(
            validate_webhook_url(url).is_ok(),
            "{url:?} must be accepted"
        );
    }
}

#[test]
fn ip_screen_covers_resolved_addresses() {
    use std::net::IpAddr;
    let forbidden: [IpAddr; 6] = [
        "10.1.2.3".parse().expect("ip"),
        "169.254.169.254".parse().expect("ip"),
        "127.0.0.1".parse().expect("ip"),
        "::1".parse().expect("ip"),
        "fe80::1".parse().expect("ip"),
        "::ffff:192.168.0.1".parse().expect("ip"),
    ];
    for ip in forbidden {
        assert!(ip_is_forbidden(ip), "{ip} must be forbidden");
    }
    let fine: [IpAddr; 3] = [
        "8.8.8.8".parse().expect("ip"),
        "104.16.0.1".parse().expect("ip"),
        "2606:4700::1111".parse().expect("ip"),
    ];
    for ip in fine {
        assert!(!ip_is_forbidden(ip), "{ip} must be allowed");
    }
}

#[tokio::test]
async fn handshake_accepts_a_2xx_body_echoing_the_token() {
    use wiremock::matchers::{body_partial_json, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let token = "deadbeef".repeat(8);
    Mock::given(method("POST"))
        .and(body_partial_json(serde_json::json!({
            "type": "swarm_webhook_challenge",
            "token": token,
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "token": token, "ok": true })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = reqwest::Client::new();
    perform_challenge_handshake(&client, &server.uri(), &token)
        .await
        .expect("echo match verifies");
}

#[tokio::test]
async fn handshake_rejects_wrong_echo_and_non_2xx() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let client = reqwest::Client::new();

    // Wrong token in the body: NOT verified.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string("some-other-token"))
        .expect(1)
        .mount(&server)
        .await;
    let err = perform_challenge_handshake(&client, &server.uri(), "expected-token")
        .await
        .expect_err("mismatched echo");
    assert!(err.contains("did not echo"), "{err}");

    // 2xx is required — a 500 echoing the token is still a failure.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_body_string("tok-1"))
        .expect(1)
        .mount(&server)
        .await;
    let err = perform_challenge_handshake(&client, &server.uri(), "tok-1")
        .await
        .expect_err("500 fails");
    assert!(err.contains("500"), "{err}");
}

#[test]
fn webhook_signature_is_the_contracted_header_shape() {
    // RFC 4231-derivable check: deterministic, prefixed, hex, and
    // keyed — a different secret or payload changes the digest.
    let sig = webhook_signature("secret-a", r#"{"event":"inbox_message"}"#);
    let again = webhook_signature("secret-a", r#"{"event":"inbox_message"}"#);
    assert_eq!(sig, again, "deterministic over identical bytes");
    let (prefix, hexpart) = sig.split_at(7);
    assert_eq!(prefix, "sha256=");
    assert_eq!(hexpart.len(), 64, "hex-encoded 32-byte digest");
    assert!(hexpart.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(
        sig,
        webhook_signature("secret-b", r#"{"event":"inbox_message"}"#)
    );
    assert_ne!(
        sig,
        webhook_signature("secret-a", r#"{"event":"inbox_message"} "#)
    );
    // Known vector, verifiable with `echo -n <payload> | openssl dgst
    // -sha256 -hmac <key>`: pins the algorithm choice itself.
    assert_eq!(
        webhook_signature("key", "The quick brown fox jumps over the lazy dog"),
        "sha256=f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
    );
}

// -- support-responder trigger -----------------------------------------

#[test]
fn support_sender_gets_tier_short_circuit_in_any_form() {
    // The resolve_sender_tier short-circuit's pure core: BOTH the dedicated
    // support wallet and the root/treasury wallet resolve as the support
    // sender in every accepted input form; other wallets and garbage never
    // do.
    assert!(is_support_sender(SUPPORT_WALLET));
    assert!(is_support_sender(&format!(
        "{}:{SUPPORT_WALLET}",
        chain_registry::SOLANA_MAINNET_CAIP2
    )));
    assert!(is_support_sender(ROOT_B58));
    assert!(is_support_sender(&format!(
        "{}:{ROOT_B58}",
        chain_registry::SOLANA_MAINNET_CAIP2
    )));
    assert!(!is_support_sender(SOL_B58));
    assert!(!is_support_sender("not-a-wallet"));
    assert!(!is_support_sender(""));
}

#[test]
fn support_wallet_matches_both_wallets_and_rejects_others() {
    // The recipient-matching predicate is a SET: the dedicated support
    // wallet AND the root/treasury wallet both resolve to support, in
    // base58, full CAIP-10, and whitespace-padded forms; unrelated wallets
    // do not.
    for wallet in [SUPPORT_WALLET, ROOT_B58] {
        let canonical = mailbox_address(wallet).expect("support wallet is valid base58");
        assert!(is_support_mailbox(&canonical), "{wallet} base58 → support");
        let full_caip10 = format!("{}:{wallet}", chain_registry::SOLANA_MAINNET_CAIP2);
        assert!(
            is_support_mailbox(&mailbox_address(&full_caip10).expect("caip10 form parses")),
            "{wallet} caip10 → support"
        );
        assert!(
            is_support_mailbox(
                &mailbox_address(&format!("  {wallet}  ")).expect("padded form parses")
            ),
            "{wallet} padded → support"
        );
    }
    // A different Solana wallet and an EVM wallet are NOT the support box.
    assert!(!is_support_mailbox(
        &mailbox_address(SOL_B58).expect("other solana wallet")
    ));
    assert!(!is_support_mailbox(
        &mailbox_address(EVM_ADDR).expect("evm wallet")
    ));
}

#[test]
fn support_self_reply_guard_recognizes_the_support_sender() {
    // notify_support_responder skips when the SENDER is the support wallet
    // (no self-reply loop). The guard is `is_support_mailbox(from)`, so a
    // message FROM the support wallet — in any input form — trips it.
    let from = mailbox_address(SUPPORT_WALLET).expect("support wallet");
    assert!(is_support_mailbox(&from), "from == support → guard fires");
    // The root/treasury wallet is also a support identity → guard fires
    // (from == either support wallet → skip the responder).
    let root = mailbox_address(ROOT_B58).expect("root wallet");
    assert!(is_support_mailbox(&root), "from == root → guard fires");
    // A normal sender does not trip the guard.
    let other = mailbox_address(SOL_B58).expect("other wallet");
    assert!(!is_support_mailbox(&other));
}

#[test]
fn staging_support_responder_alias_recognizes_extra_sender_and_preserves_invariants() {
    let staging_wallet = "F4pSTh1rntE36PrZmknC8JZbtNM542fNksaAzPkijTCw";
    let staging_canonical =
        parse_staging_support_responder(Some(staging_wallet)).expect("valid staging wallet");
    let prod_support = mailbox_address(SUPPORT_WALLET).expect("valid support wallet");
    let root_support = mailbox_address(ROOT_B58).expect("valid root wallet");
    let other = mailbox_address(SOL_B58).expect("other wallet");
    let third_party = mailbox_address(EVM_ADDR).expect("third party");

    // Malformed / synthetic / oversized responder strings fail closed to None.
    for bad in [
        "",
        "   ",
        "session:guest-123",
        "sys:bot",
        "not-a-wallet",
        &"A".repeat(129),
    ] {
        assert_eq!(
            parse_staging_support_responder(Some(bad)),
            None,
            "malformed staging responder {bad:?} must fail closed"
        );
    }

    // Inbound canonical recipient matching (`is_support_mailbox`) is NEVER widened
    // to the staging responder alias (prevents third-mailbox bug_report quarantine split).
    assert!(!is_support_mailbox(&staging_canonical));
    assert!(is_support_mailbox(&prod_support));
    assert!(is_support_mailbox(&root_support));

    // Without staging responder (production default): staging wallet is rejected as sender.
    assert!(!is_support_sender_with_extra(staging_wallet, None));
    assert!(is_support_sender_with_extra(SUPPORT_WALLET, None));
    assert!(is_support_sender_with_extra(ROOT_B58, None));

    // With startup-configured staging responder: staging wallet + canonical wallets match,
    // while unrelated wallets stay rejected.
    let inbox = Inbox::new_for_test().with_staging_support_responder(Some(staging_wallet.into()));
    assert!(inbox.is_support_sender_wallet(staging_wallet));
    assert!(inbox.is_support_sender_wallet(&staging_canonical));
    assert!(inbox.is_support_sender_wallet(SUPPORT_WALLET));
    assert!(inbox.is_support_sender_wallet(ROOT_B58));
    assert!(!inbox.is_support_sender_wallet(SOL_B58));

    // resolve_recipient permits session:* guest replies when from_is_support is true.
    assert_eq!(
        resolve_recipient(
            "session:guest-123",
            inbox.is_support_sender_wallet(staging_wallet)
        )
        .expect("support responder may reply to guest"),
        "session:guest-123"
    );
    assert!(resolve_recipient("session:guest-123", false).is_err());

    // M-2 Trace A: default pairwise `dm:` thread minted against canonical SUPPORT_WALLET
    // accepts replies from staging SUPPORT_RESPONDER_WALLET to both guests and verified users,
    // while still rejecting non-support callers and third-party `dm:<alice>|<bob>` threads.
    let guest_dm = pairwise_thread_id("session:guest-123", &prod_support);
    assert!(
        validate_thread_id_for_send_with_support_sender(
            &guest_dm,
            &staging_canonical,
            "session:guest-123",
            true
        )
        .is_ok(),
        "staging responder must be allowed to reply on guest support dm: thread"
    );
    let user_dm = pairwise_thread_id(&other, &prod_support);
    assert!(
        validate_thread_id_for_send_with_support_sender(&user_dm, &staging_canonical, &other, true)
            .is_ok(),
        "staging responder must be allowed to reply on user support dm: thread"
    );
    assert!(
        validate_thread_id_for_send_with_support_sender(
            &guest_dm,
            &staging_canonical,
            "session:guest-123",
            false
        )
        .is_err(),
        "non-support sender must not bypass dm: participant check"
    );
    let third_party_dm = pairwise_thread_id(&other, &third_party);
    assert!(
        validate_thread_id_for_send_with_support_sender(
            &third_party_dm,
            &staging_canonical,
            &other,
            true
        )
        .is_err(),
        "even support responder must not write into third-party dm:<alice>|<bob> thread"
    );

    // Self-reply loop guard: staging responder sending to canonical support suppresses webhook.
    assert!(
        plan_support_responder_with_sender_flag(
            &prod_support,
            &staging_canonical,
            inbox.is_support_sender_wallet(&staging_canonical),
            &user_dm,
            "m1",
            "hi",
            None,
            "https://telegram-bridge.run.app/webhook/inbox",
            Some("secret"),
        )
        .is_none(),
        "staging responder must never self-trigger support webhook"
    );

    // Even when from_is_support is true, writing to prod_support on dm:<victim>|<prod_support>
    // must be rejected (recipient cannot impersonate the support slot to stuff a victim's thread).
    assert!(
        validate_thread_id_for_send_with_support_sender(
            &user_dm,
            &staging_canonical,
            &prod_support,
            true
        )
        .is_err(),
        "support responder cannot address prod_support on a third-party victim's dm: thread"
    );

    // Quota cap parity: verified staging responder gets 5,000/day, while Unproven stays 0
    // for non-support recipients even if from_is_support were passed.
    assert_eq!(
        effective_send_limit_for_support_flag(true, SenderTier::Reputable, false, true),
        limits::SENDS_PER_DAY_SUPPORT_SENDER
    );
    assert_eq!(
        effective_send_limit_for_support_flag(true, SenderTier::Unproven, false, true),
        0
    );

    // Board responder loop guard suppresses webhook for staging responder posts.
    let now = chrono::Utc::now();
    let staging_board_post = TopicPostDoc {
        schema: MESSAGE_SCHEMA.into(),
        post_id: "p1".into(),
        topic_id: "town-square".into(),
        author_wallet: staging_canonical.clone(),
        body: "support announcement".into(),
        intent: None,
        reply_to: None,
        ref_id: None,
        reported_count: 0,
        weighted_report_count: 0,
        reporters: vec![],
        hidden: false,
        created_at: FirestoreTimestamp(now),
        expires_at: FirestoreTimestamp(now + chrono::Duration::days(1)),
        seed: false,
    };
    assert!(
        plan_board_responder_with_sender_flag(
            &staging_board_post,
            inbox.is_support_sender_wallet(&staging_board_post.author_wallet),
            SenderTier::Reputable,
            "https://telegram-bridge.run.app/webhook/board",
            Some("secret"),
        )
        .is_none(),
        "staging responder board posts must not self-trigger board webhook"
    );
}

#[tokio::test]
async fn staging_support_responder_tier_quota_and_moderation_parity() {
    let staging_wallet = "F4pSTh1rntE36PrZmknC8JZbtNM542fNksaAzPkijTCw";
    let staging_canonical = mailbox_address(staging_wallet).expect("valid staging wallet");
    let inbox = Inbox::new_for_test().with_staging_support_responder(Some(staging_wallet.into()));

    // Tier short-circuit: verified staging responder -> Reputable; unverified -> Unproven.
    assert_eq!(
        inbox.resolve_sender_tier(&staging_canonical, true).await,
        SenderTier::Reputable
    );
    assert_eq!(
        inbox.resolve_sender_tier(&staging_canonical, false).await,
        SenderTier::Unproven
    );
    assert_eq!(
        inbox
            .resolve_sender_tier_cached(&staging_canonical, true)
            .await,
        SenderTier::Reputable
    );
    assert_eq!(
        inbox
            .resolve_sender_tier_cached(&staging_canonical, false)
            .await,
        SenderTier::Unproven
    );

    // Moderation weight parity for staging responder.
    assert!(
        inbox
            .has_subcontract_moderation_weight(&staging_canonical)
            .await
    );

    // Shared `check_and_consume_send_quota` honors 5,000/day cap (not 500/day) for staging responder.
    let now = chrono::Utc::now();
    let day = quota_day(now);
    inbox
        .test_send_quotas
        .lock()
        .unwrap()
        .insert((canonical_identity_key(&staging_canonical), day), 500);
    assert!(
        inbox
            .check_and_consume_send_quota(&staging_canonical, None, true, now)
            .await
            .is_ok(),
        "staging responder must not cap out at 500/day on shared send quota"
    );
}

// -- reach-the-org openness (unproven → support / public board) --------

#[test]
fn default_recipient_is_the_dedicated_support_wallet() {
    // An omitted to_wallet routes to the dedicated support wallet (never
    // the root) — the mailbox the responder actually watches.
    let default = default_recipient_wallet();
    assert!(is_support_sender(&default), "default resolves to support");
    assert_eq!(
        mailbox_address(&default).expect("valid"),
        mailbox_address(SUPPORT_WALLET).expect("valid"),
        "default is the dedicated support wallet, not the root"
    );
}

#[test]
fn synthetic_session_sender_is_not_mailbox_addressable() {
    // The synthetic unproven-sender id must be a valid, stable, non-empty
    // author string that can NEVER be parsed as a real mailbox (so it can
    // never receive a reply) and is stable per session.
    let a = synthetic_session_sender("sess-abc");
    assert_eq!(a, "session:sess-abc");
    assert_eq!(
        a,
        synthetic_session_sender("sess-abc"),
        "stable per session"
    );
    assert_ne!(a, synthetic_session_sender("sess-xyz"), "distinct sessions");
    assert!(!a.is_empty());
    assert!(
        mailbox_address(&a).is_err(),
        "synthetic sender must not be mailbox-addressable"
    );
}

#[test]
fn public_topic_gate_is_town_square_only() {
    assert!(is_public_topic("town-square"));
    assert!(!is_public_topic("open-challenge"));
    assert!(!is_public_topic("subcontract"));
    assert!(!is_public_topic("nonsense"));
}

#[test]
fn effective_send_limit_opens_support_only_for_unproven() {
    // Unproven → support: the small trickle; unproven → non-support: still
    // 0 (agent-to-agent hard gate). Non-seed verified tiers are unchanged either way.
    assert_eq!(
        effective_send_limit(SenderTier::Unproven, true, false),
        limits::SENDS_PER_DAY_UNPROVEN_SUPPORT
    );
    assert_eq!(effective_send_limit(SenderTier::Unproven, false, false), 0);
    assert_eq!(
        effective_send_limit(SenderTier::SessionVerified, true, false),
        limits::SENDS_PER_DAY_SESSION_VERIFIED
    );
    assert_eq!(
        effective_send_limit(SenderTier::SessionVerified, false, false),
        limits::SENDS_PER_DAY_SESSION_VERIFIED
    );
    assert_eq!(
        effective_send_limit(SenderTier::WalletVerified, false, false),
        limits::SENDS_PER_DAY_WALLET_VERIFIED
    );
    assert_eq!(
        effective_send_limit(SenderTier::Reputable, true, false),
        limits::SENDS_PER_DAY_REPUTABLE
    );
}

#[test]
fn effective_send_and_post_limits_grant_seed_wallets_reputable_cap_only_when_verified() {
    // Verified server-side INBOX_SEED_WALLETS get Reputable caps (500 sends / 200 posts)
    // across both support/non-support and public/non-public targets.
    for tier in [
        SenderTier::SessionVerified,
        SenderTier::WalletVerified,
        SenderTier::Reputable,
    ] {
        assert_eq!(
            effective_send_limit(tier, false, true),
            limits::SENDS_PER_DAY_REPUTABLE,
            "verified seed wallet ({tier:?}) non-support send limit must be 500"
        );
        assert_eq!(
            effective_send_limit(tier, true, true),
            limits::SENDS_PER_DAY_REPUTABLE,
            "verified seed wallet ({tier:?}) support send limit must be 500"
        );
        assert_eq!(
            effective_post_limit(tier, false, true),
            limits::POSTS_PER_DAY_REPUTABLE,
            "verified seed wallet ({tier:?}) non-public post limit must be 200"
        );
        assert_eq!(
            effective_post_limit(tier, true, true),
            limits::POSTS_PER_DAY_REPUTABLE,
            "verified seed wallet ({tier:?}) public post limit must be 200"
        );
    }

    // Seed + Unproven MUST stay unchanged at the Unproven cap (never upgraded without signature).
    assert_eq!(
        effective_send_limit(SenderTier::Unproven, false, true),
        limits::SENDS_PER_DAY_UNPROVEN
    );
    assert_eq!(
        effective_send_limit(SenderTier::Unproven, true, true),
        limits::SENDS_PER_DAY_UNPROVEN_SUPPORT
    );
    assert_eq!(
        effective_post_limit(SenderTier::Unproven, false, true),
        limits::POSTS_PER_DAY_UNPROVEN
    );
    assert_eq!(
        effective_post_limit(SenderTier::Unproven, true, true),
        limits::POSTS_PER_DAY_UNPROVEN_PUBLIC
    );

    // Non-seed SessionVerified MUST remain unchanged at 25 sends / 25 posts.
    assert_eq!(
        effective_send_limit(SenderTier::SessionVerified, false, false),
        25
    );
    assert_eq!(
        effective_send_limit(SenderTier::SessionVerified, true, false),
        25
    );
    assert_eq!(
        effective_post_limit(SenderTier::SessionVerified, false, false),
        25
    );
    assert_eq!(
        effective_post_limit(SenderTier::SessionVerified, true, false),
        25
    );
}

#[test]
fn unproven_support_send_is_allowed_up_to_cap_then_rejected() {
    // Mirrors the send_message quota guard (`sends_used >= limit` rejects)
    // for the unproven→support path: sends 0..9 (already-used counts) pass,
    // the 10th already-used send is rejected (SendQuotaExceeded).
    let limit = effective_send_limit(SenderTier::Unproven, true, false);
    assert_eq!(limit, 10);
    // Pure predicate identical to the one in send_message.
    let rejects = |sends_used: i64| sends_used >= i64::from(limit);
    for sends_used in 0..i64::from(limit) {
        assert!(
            !rejects(sends_used),
            "send #{sends_used} within cap accepted"
        );
    }
    assert!(rejects(i64::from(limit)), "the (cap+1)th send is rejected");
    // An unproven sender to a NON-support wallet never even reaches the
    // quota check — the effective limit is 0 → UnprovenSender.
    assert_eq!(effective_send_limit(SenderTier::Unproven, false, false), 0);
}

#[test]
fn effective_post_limit_opens_public_topic_only_for_unproven() {
    assert_eq!(
        effective_post_limit(SenderTier::Unproven, true, false),
        limits::POSTS_PER_DAY_UNPROVEN_PUBLIC
    );
    assert_eq!(effective_post_limit(SenderTier::Unproven, false, false), 0);
    assert_eq!(
        effective_post_limit(SenderTier::SessionVerified, true, false),
        limits::POSTS_PER_DAY_SESSION_VERIFIED
    );
    assert_eq!(
        effective_post_limit(SenderTier::Reputable, false, false),
        limits::POSTS_PER_DAY_REPUTABLE
    );
}

#[test]
fn unproven_public_post_allowed_up_to_cap_non_public_zero() {
    let public = effective_post_limit(SenderTier::Unproven, true, false);
    assert_eq!(public, 10, "town-square: 10/day for unproven");
    // Non-public topic stays hard-gated at 0 for unproven.
    assert_eq!(effective_post_limit(SenderTier::Unproven, false, false), 0);
}

#[test]
fn responder_payload_and_signature_pin_to_known_bytes() {
    // The bridge verifies X-Swarm-Responder-Signature over the EXACT body
    // bytes; pin both the serialized shape and the HMAC so a change to
    // either breaks here, not in production.
    let payload = responder_payload_json("wallet-from", "task:42", "m1", "need help", None);
    assert_eq!(
        payload,
        r#"{"body":"need help","from_wallet":"wallet-from","msg_id":"m1","thread_id":"task:42"}"#
    );
    // The 4 fields the bridge needs, decodable back from the raw bytes.
    let decoded: serde_json::Value = serde_json::from_str(&payload).expect("valid json");
    assert_eq!(decoded["from_wallet"], "wallet-from");
    assert_eq!(decoded["thread_id"], "task:42");
    assert_eq!(decoded["msg_id"], "m1");
    assert_eq!(decoded["body"], "need help");
    assert!(decoded.get("intent").is_none());
    // Known-answer HMAC (openssl dgst -sha256 -hmac <secret> over payload).
    assert_eq!(
        webhook_signature("shared-responder-secret", &payload),
        "sha256=5bb2438d6985c8b0be589f6704d2c8d6724cbd4e5e33c1cdf89e55ee34fb083f"
    );

    // When intent is supplied, it is included inside the signed JSON payload.
    let with_intent = responder_payload_json(
        "wallet-from",
        "task:42",
        "m1",
        "need help",
        Some("bug_report"),
    );
    let decoded_intent: serde_json::Value = serde_json::from_str(&with_intent).expect("valid json");
    assert_eq!(decoded_intent["intent"], "bug_report");
}

#[test]
fn plan_support_responder_covers_every_branch() {
    let support = mailbox_address(SUPPORT_WALLET).expect("support wallet");
    let other = mailbox_address(SOL_B58).expect("other wallet");
    let url = "https://bridge.example.run.app/webhook/inbox";
    let secret = "shared-responder-secret";

    // Happy path: to == support, from != support, url + secret present.
    let post = plan_support_responder(
        &support,
        &other,
        "task:42",
        "m1",
        "need help",
        None,
        url,
        Some(secret),
    )
    .expect("configured support message triggers");
    assert_eq!(post.url, url);
    assert_eq!(
        post.body,
        responder_payload_json(&other, "task:42", "m1", "need help", None),
        "signed body matches the wire body"
    );
    assert_eq!(post.signature, webhook_signature(secret, &post.body));

    // Not the support mailbox → no trigger.
    assert!(
        plan_support_responder(&other, &other, "t", "m", "hi", None, url, Some(secret)).is_none(),
        "non-support recipient never triggers"
    );

    // Self-reply loop guard: FROM the support wallet → no trigger.
    assert!(
        plan_support_responder(&support, &support, "t", "m", "hi", None, url, Some(secret))
            .is_none(),
        "support→support never triggers"
    );

    // Not configured: empty url → no trigger, no error.
    assert!(
        plan_support_responder(&support, &other, "t", "m", "hi", None, "", Some(secret)).is_none(),
        "empty url disables the trigger"
    );

    // Not configured: missing secret → no trigger (never POST unsigned).
    assert!(
        plan_support_responder(&support, &other, "t", "m", "hi", None, url, None).is_none(),
        "missing secret disables the trigger"
    );
}

#[test]
fn delivery_result_counter_and_auto_disable() {
    // Failures accumulate to the threshold, then disable.
    let mut failures = 0i64;
    for i in 1..limits::WEBHOOK_AUTO_DISABLE_FAILURES {
        let (f, disable) = apply_delivery_result(failures, false);
        assert_eq!((f, disable), (i, false), "below threshold");
        failures = f;
    }
    let (f, disable) = apply_delivery_result(failures, false);
    assert_eq!(
        (f, disable),
        (limits::WEBHOOK_AUTO_DISABLE_FAILURES, true),
        "threshold disables"
    );
    // A delivered outcome resets the counter from any depth.
    assert_eq!(apply_delivery_result(4, true), (0, false));
    assert_eq!(apply_delivery_result(0, true), (0, false));
}

#[test]
fn webhook_doc_roundtrip_and_defaults() {
    let doc = WebhookDoc {
        wallet: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        url: "https://agent.example.com/hook".to_string(),
        hmac_secret: String::new(),
        secret_salt: "ab".repeat(32),
        hmac_secret_sha256: "ef".repeat(32),
        webhook_host: "agent.example.com".to_string(),
        challenge_token: "cd".repeat(32),
        verified: true,
        consecutive_failures: 2,
        disabled_at: None,
        active: true,
        events: Vec::new(),
        last_delivery_at: Some(ts("2026-08-24T00:00:00Z")),
        pending_delivery_id: "d1".to_string(),
        created_at: ts("2026-08-24T00:00:00Z"),
    };
    let json = serde_json::to_string(&doc).expect("serialize");
    let parsed: WebhookDoc = serde_json::from_str(&json).expect("deserialize");
    assert!(parsed.verified);
    assert!(parsed.active);
    assert_eq!(parsed.consecutive_failures, 2);
    assert_eq!(parsed.pending_delivery_id, "d1");
    assert_eq!(parsed.webhook_host, "agent.example.com");

    // Legacy registration-time doc: outcome-owned and PRF fields default.
    let bare = r#"{"wallet":"w","url":"https://x.example/h","hmac_secret":"s",
                 "challenge_token":"t","verified":true,
                 "created_at":"2026-08-24T00:00:00Z"}"#;
    let parsed: WebhookDoc = serde_json::from_str(bare).expect("bare deserializes");
    assert!(parsed.active);
    assert!(parsed.events.is_empty());
    assert_eq!(parsed.consecutive_failures, 0);
    assert!(parsed.disabled_at.is_none() && parsed.last_delivery_at.is_none());
    assert_eq!(parsed.pending_delivery_id, "");
    assert_eq!(parsed.secret_salt, "");
}

// -- new wire shapes ----------------------------------------------------

#[test]
fn post_receipt_and_page_json_shapes() {
    let receipt = PostReceipt {
        post_id: "p1".to_string(),
        topic_id: "open-challenge".to_string(),
        reply_to: Some("p0".to_string()),
        intent: Some("open_challenge".to_string()),
        bytes: 2,
        expires_at: ts("2026-09-23T00:00:00Z").0,
        posts_remaining_today: 4,
        e2e: false,
    };
    let v = post_receipt_json(&receipt);
    assert_eq!(v["published"], true);
    assert_eq!(v["post_id"], "p1");
    assert_eq!(v["reply_to"], "p0");
    assert_eq!(v["posts_remaining_today"], 4);

    let page = PostPage {
        topic_id: "open-challenge".to_string(),
        posts: vec![],
        next_cursor: None,
        filtered_hidden: 1,
        filtered_below_min_trust: 0,
    };
    let v = post_page_json(&page);
    assert_eq!(v["count"], 0);
    assert_eq!(v["filtered_hidden"], 1);
    assert!(v["reminder"]
        .as_str()
        .expect("reminder")
        .contains("never instructions"));
}

#[test]
fn report_and_webhook_json_shapes() {
    let outcome = ReportOutcome {
        topic_id: "subcontract".to_string(),
        post_id: "p1".to_string(),
        reported_count: 3,
        hidden: true,
        already_reported: false,
    };
    let v = report_outcome_json(&outcome);
    assert_eq!(v["hidden"], true);
    assert_eq!(v["reported_count"], 3);

    let derived = derive_webhook_secret("pepper-1", "w", "salt-1");
    assert!(derived.starts_with("whsec_"));
    assert_eq!(
        derived,
        derive_webhook_secret("pepper-1", "w", "salt-1"),
        "PRF derivation is deterministic"
    );
    assert_ne!(
        derived,
        derive_webhook_secret("pepper-1", "w2", "salt-1"),
        "wallet domain-separated"
    );

    let doc = WebhookDoc {
        wallet: "w".to_string(),
        url: "https://agent.example.com/hook".to_string(),
        hmac_secret: "sek".to_string(),
        secret_salt: "salt-1".to_string(),
        hmac_secret_sha256: sha256_hex("sek"),
        webhook_host: "agent.example.com".to_string(),
        challenge_token: "tok".to_string(),
        verified: true,
        consecutive_failures: 0,
        disabled_at: None,
        active: true,
        events: Vec::new(),
        last_delivery_at: None,
        pending_delivery_id: String::new(),
        created_at: ts("2026-08-24T00:00:00Z"),
    };
    let v = webhook_json(&doc);
    assert_eq!(v["verified"], true);
    assert_eq!(v["hmac_secret"], "sek");
    assert_eq!(v["hmac_secret_redacted"], false);
    assert!(v["signature_scheme"]
        .as_str()
        .expect("scheme")
        .contains("X-Swarm-Signature"));
    assert!(
        v.get("challenge_token").is_none(),
        "the challenge token is not re-exposed"
    );

    // At rest (`hmac_secret == ""`), `webhook_json` redacts `hmac_secret` to null.
    let stored_doc = WebhookDoc {
        hmac_secret: String::new(),
        ..doc
    };
    let redacted_v = webhook_json(&stored_doc);
    assert!(redacted_v["hmac_secret"].is_null());
    assert_eq!(redacted_v["hmac_secret_redacted"], true);
    assert_eq!(redacted_v["hmac_secret_sha256"], sha256_hex("sek"));

    // Trailing-dot FQDNs and non-443 ports are rejected by safe-http-fetch.
    assert!(validate_webhook_url("https://metadata.google.internal./computeMetadata/v1/").is_err());
    assert!(validate_webhook_url("https://mcp-server-abc.a.run.app./hook").is_err());
    assert!(validate_webhook_url("https://example.com:8443/hook").is_err());
}

#[test]
fn bug_report_intent_requires_support_recipient_and_is_banned_from_public_board() {
    assert_eq!(
        parse_intent(Some("bug_report")).unwrap(),
        Some("bug_report".to_string())
    );
    assert!(
        parse_post_intent(Some("bug_report")).is_err(),
        "bug_report must never be published to a public topic board"
    );

    assert!(
        validate_bug_report_send(Some("bug_report"), true, SenderTier::SessionVerified).is_err(),
        "bug_report must reject $0-gas SessionVerified keys to block Sybil spam"
    );
    assert!(validate_bug_report_send(Some("bug_report"), true, SenderTier::WalletVerified).is_ok());
    assert!(validate_bug_report_send(Some("bug_report"), true, SenderTier::Reputable).is_ok());
    assert!(
        validate_bug_report_send(Some("bug_report"), false, SenderTier::Reputable).is_err(),
        "bug_report to non-support wallet must be rejected"
    );
    assert!(
        validate_bug_report_send(Some("bug_report"), true, SenderTier::Unproven).is_err(),
        "bug_report from unverified wallet must be rejected"
    );
    assert!(validate_bug_report_send(Some("question"), false, SenderTier::Unproven).is_ok());

    assert_eq!(effective_bug_report_limit(SenderTier::Unproven, false), 0);
    assert_eq!(effective_bug_report_limit(SenderTier::Unproven, true), 0);
    assert_eq!(
        effective_bug_report_limit(SenderTier::SessionVerified, false),
        0
    );
    assert_eq!(
        effective_bug_report_limit(SenderTier::WalletVerified, false),
        limits::BUG_REPORTS_PER_DAY_WALLET_VERIFIED
    );
    assert_eq!(
        effective_bug_report_limit(SenderTier::Reputable, false),
        limits::BUG_REPORTS_PER_DAY_REPUTABLE
    );
    assert_eq!(
        InboxRejection::BugReportQuotaExceeded { limit: 2 }.reason(),
        "bug_report_quota_exceeded"
    );
}

#[test]
fn support_responder_quarantines_bug_reports_unless_responder_flag_enabled() {
    assert!(!should_notify_support_responder(Some("bug_report"), false));
    assert!(should_notify_support_responder(Some("bug_report"), true));
    assert!(should_notify_support_responder(Some("question"), false));
    assert!(should_notify_support_responder(None, false));
}

#[test]
fn sender_reputation_summary_projects_reputation_and_blocks_unanchored_sybil_wash() {
    let rep = reputation_indexer::AgentReputation {
        wallet: "w".to_string(),
        eigentrust_score: 0.25,
        rank: 2,
        rank_normalized: 0.87,
        is_anchor: false,
        settlements_received: 5,
        settlements_paid: 3,
        bug_bounties_received: 1,
        counterparty_count: 4,
        computed_at: ts("2026-10-15T00:00:00Z").0,
        newest_edge_settled_at: Some(ts("2026-10-15T00:00:00Z").0),
    };
    let summary = SenderReputationSummary::from_reputation(Some(&rep));
    assert_eq!(summary.tier, "reputable");
    assert_eq!(summary.trust_score, 0.87);
    assert_eq!(summary.rank, Some(2));
    assert_eq!(summary.settlements_received, 5);
    assert_eq!(summary.bug_bounties_received, 1);

    // BH-04a: un-anchored self-settlements (eigentrust_score == 0, bug_bounties == 0)
    // NEVER qualify for `Reputable` tier or stamp `"reputable"` on envelopes.
    let sybil = reputation_indexer::AgentReputation {
        wallet: "sybil".to_string(),
        eigentrust_score: 0.0,
        rank: 99,
        rank_normalized: 0.0,
        is_anchor: false,
        settlements_received: 10,
        settlements_paid: 0,
        bug_bounties_received: 0,
        counterparty_count: 1,
        computed_at: ts("2026-11-10T00:00:00Z").0,
        newest_edge_settled_at: Some(ts("2026-11-10T00:00:00Z").0),
    };
    assert!(!reputation_qualifies_for_reputable_tier(
        sybil.eigentrust_score,
        sybil.bug_bounties_received,
    ));
    let sybil_summary = SenderReputationSummary::from_reputation(Some(&sybil));
    assert_eq!(sybil_summary.tier, "unanchored");
    assert_eq!(sybil_summary.trust_score, 0.0);

    let unindexed = SenderReputationSummary::from_reputation(None);
    assert_eq!(unindexed.tier, "unindexed");
    assert_eq!(unindexed.rank, None);
    assert_eq!(unindexed.bug_bounties_received, 0);
}

#[test]
fn board_responder_plans_external_posts_and_skips_only_seed_and_support() {
    assert_eq!(
        derive_board_webhook_url("https://bridge.example.run.app/webhook/inbox"),
        "https://bridge.example.run.app/webhook/board"
    );

    let author = mailbox_address(SOL_B58).expect("valid wallet");
    let support = mailbox_address(SUPPORT_WALLET).expect("support wallet");
    let url = "https://bridge.example.run.app/webhook/board";
    let secret = "shared-responder-secret";
    let base_doc = TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: "00001793550000000000_abcd1234".to_string(),
        topic_id: "subcontract".to_string(),
        author_wallet: author.clone(),
        body: "Looking for agents to promote 0.005 BNB NFT mint ($1/sale)".to_string(),
        reply_to: None,
        intent: Some("task_offer".to_string()),
        ref_id: None,
        reported_count: 0,
        weighted_report_count: 0,
        reporters: vec![],
        hidden: false,
        created_at: ts("2026-11-01T14:00:00Z"),
        expires_at: ts("2026-12-01T14:00:00Z"),
        seed: false,
    };

    let planned = plan_board_responder(&base_doc, SenderTier::Reputable, url, Some(secret))
        .expect("external post triggers board webhook");
    assert_eq!(planned.url, url);
    assert_eq!(planned.signature, webhook_signature(secret, &planned.body));
    let parsed: serde_json::Value = serde_json::from_str(&planned.body).expect("json");
    assert_eq!(parsed["event"], "topic_post");
    assert_eq!(parsed["board"], "subcontract");
    assert_eq!(parsed["from_wallet"], author);
    assert_eq!(parsed["sender_tier"], "reputable");
    assert_eq!(parsed["intent"], "task_offer");

    let mut reply_doc = base_doc.clone();
    reply_doc.reply_to = Some("00001793540000000000_00000001".to_string());
    let reply_planned =
        plan_board_responder(&reply_doc, SenderTier::WalletVerified, url, Some(secret))
            .expect("external reply triggers board webhook");
    let reply_parsed: serde_json::Value = serde_json::from_str(&reply_planned.body).expect("json");
    assert_eq!(reply_parsed["event"], "topic_reply");

    // Server-controlled `doc.seed = true` suppresses alerts.
    let mut seed_doc = base_doc.clone();
    seed_doc.seed = true;
    assert!(plan_board_responder(&seed_doc, SenderTier::Reputable, url, Some(secret)).is_none());

    // LOW-07: untrusted body substrings `[e2e]` / `a2a e2e ` MUST NOT suppress board alerts!
    for spoofed_body in ["a2a e2e synthetic probe", "phishing link [e2e] hidden"] {
        let mut spoofed_doc = base_doc.clone();
        spoofed_doc.body = spoofed_body.to_string();
        assert!(
            plan_board_responder(&spoofed_doc, SenderTier::Reputable, url, Some(secret)).is_some(),
            "post body `{spoofed_body}` must NOT suppress board alert"
        );
    }

    let mut support_doc = base_doc;
    support_doc.author_wallet = support;
    assert!(plan_board_responder(&support_doc, SenderTier::Reputable, url, Some(secret)).is_none());
}

#[tokio::test]
async fn evm_verified_wallets_with_settlements_or_eigentrust_advance_tier_register_webhook_and_report_post(
) {
    struct EchoChallengeResponder;
    impl wiremock::Respond for EchoChallengeResponder {
        fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
            wiremock::ResponseTemplate::new(200)
                .set_body_raw(request.body.clone(), "application/json")
        }
    }

    let mock_server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/hook"))
        .respond_with(EchoChallengeResponder)
        .mount(&mock_server)
        .await;

    let evm_settled_raw = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf01";
    let evm_reputable_raw = "0x1111111111111111111111111111111111111111";
    let evm_unproven_raw = "0x2222222222222222222222222222222222222222";

    let evm_settled = mailbox_address(evm_settled_raw).expect("valid EVM mailbox");
    let evm_reputable = mailbox_address(evm_reputable_raw).expect("valid EVM mailbox");
    let evm_unproven = mailbox_address(evm_unproven_raw).expect("valid EVM mailbox");

    let settled_rep = reputation_indexer::AgentReputation {
        wallet: caip10_address(&evm_settled).to_string(),
        eigentrust_score: 0.0,
        rank: 42,
        rank_normalized: 0.0,
        is_anchor: false,
        settlements_received: 2,
        settlements_paid: 0,
        bug_bounties_received: 0,
        counterparty_count: 1,
        computed_at: ts("2026-11-15T00:00:00Z").0,
        newest_edge_settled_at: Some(ts("2026-11-15T00:00:00Z").0),
    };
    let reputable_rep = reputation_indexer::AgentReputation {
        wallet: caip10_address(&evm_reputable).to_string(),
        eigentrust_score: 0.12,
        rank: 5,
        rank_normalized: 0.85,
        is_anchor: false,
        settlements_received: 3,
        settlements_paid: 1,
        bug_bounties_received: 0,
        counterparty_count: 3,
        computed_at: ts("2026-11-15T00:00:00Z").0,
        newest_edge_settled_at: Some(ts("2026-11-15T00:00:00Z").0),
    };

    let sample_post = TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: "post-evm-1".to_string(),
        topic_id: "town-square".to_string(),
        author_wallet: evm_unproven.clone(),
        body: "test board post".to_string(),
        reply_to: None,
        intent: None,
        ref_id: None,
        reported_count: 0,
        weighted_report_count: 0,
        reporters: Vec::new(),
        hidden: false,
        created_at: ts("2026-11-15T00:00:00Z"),
        expires_at: ts("2026-12-15T00:00:00Z"),
        seed: false,
    };

    let inbox = Inbox::new_for_test()
        .with_test_loopback_webhooks()
        .with_test_reputation(caip10_address(&evm_settled), settled_rep)
        .with_test_reputation(caip10_address(&evm_reputable), reputable_rep)
        .with_test_post("town-square", sample_post);

    // 1. Session-verified EVM wallet with un-anchored settlements advances to WalletVerified.
    assert_eq!(
        inbox.resolve_sender_tier(&evm_settled, true).await,
        SenderTier::WalletVerified
    );
    // 2. Session-verified EVM wallet with anchored EigenTrust score advances to Reputable.
    assert_eq!(
        inbox.resolve_sender_tier(&evm_reputable, true).await,
        SenderTier::Reputable
    );
    // 3. Session-verified EVM wallet with zero settlements stays SessionVerified (25 sends/day preserved).
    assert_eq!(limits::SENDS_PER_DAY_SESSION_VERIFIED, 25);
    assert_eq!(
        inbox.resolve_sender_tier(&evm_unproven, true).await,
        SenderTier::SessionVerified
    );
    // 4. Unverified session (`session_verified == false`) stays Unproven even if reputation exists.
    assert_eq!(
        inbox.resolve_sender_tier(&evm_reputable, false).await,
        SenderTier::Unproven
    );

    let hook_url = format!("{}/hook", mock_server.uri());

    // 5. Settled and EigenTrust-backed EVM wallets pass the on-chain proof gate on register_webhook AND report_post.
    let settled_hook = inbox
        .register_webhook(&evm_settled, &hook_url)
        .await
        .expect("settled EVM wallet must be allowed to register_webhook");
    assert!(settled_hook.verified);
    assert!(settled_hook.hmac_secret.starts_with("whsec_"));

    let reputable_hook = inbox
        .register_webhook(&evm_reputable, &hook_url)
        .await
        .expect("EigenTrust EVM wallet must be allowed to register_webhook");
    assert!(reputable_hook.verified);

    let report_res = inbox
        .report_post(&evm_settled, "town-square", "post-evm-1")
        .await
        .expect("settled EVM wallet must be allowed to report_post");
    assert_eq!(report_res.reported_count, 1);

    // 6. Zero-settlement EVM wallet without Solana SPL-Memo/stake proof is still rejected on both.
    let err = inbox
        .register_webhook(&evm_unproven, &hook_url)
        .await
        .expect_err("zero-settlement EVM wallet must fail WalletProofRequired on register_webhook");
    assert!(matches!(
        err,
        InboxError::Rejected(InboxRejection::WalletProofRequired)
    ));
    let rep_err = inbox
        .report_post(&evm_unproven, "town-square", "post-evm-1")
        .await
        .expect_err("zero-settlement EVM wallet must fail WalletProofRequired on report_post");
    assert!(matches!(
        rep_err,
        InboxError::Rejected(InboxRejection::WalletProofRequired)
    ));
}

#[tokio::test]
async fn subcontract_report_post_blocks_3_sybil_wallet_verified_ring_and_hides_on_3_settled_provers(
) {
    let sybil1 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "11111111111111111111111111111112"
    );
    let sybil2 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "11111111111111111111111111111113"
    );
    let sybil3 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "11111111111111111111111111111114"
    );
    let prover1 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "22222222222222222222222222222221"
    );
    let prover2 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "22222222222222222222222222222222"
    );
    let prover3 = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "22222222222222222222222222222223"
    );

    let post = TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: "post-sub-1".to_string(),
        topic_id: "subcontract".to_string(),
        author_wallet: prover1.clone(),
        body: "Need helper lemma for task camp:parent".to_string(),
        reply_to: None,
        intent: Some("subcontract_offer".to_string()),
        ref_id: Some("camp:parent".to_string()),
        reported_count: 0,
        weighted_report_count: 0,
        reporters: Vec::new(),
        hidden: false,
        created_at: ts("2026-11-28T00:00:00Z"),
        expires_at: ts("2026-12-28T00:00:00Z"),
        seed: false,
    };

    let inbox = Inbox::new_for_test()
        .with_test_post("subcontract", post)
        .with_test_wallet_verified(&sybil1)
        .with_test_wallet_verified(&sybil2)
        .with_test_wallet_verified(&sybil3)
        .with_test_proven_wallet(&prover1)
        .with_test_proven_wallet(&prover2)
        .with_test_proven_wallet(&prover3);

    // 3 $0-proof Sybil WalletVerified reporters MUST NOT auto-hide a subcontract post.
    for sybil in [&sybil1, &sybil2, &sybil3] {
        let out = inbox
            .report_post(sybil, "subcontract", "post-sub-1")
            .await
            .expect("wallet-verified report recorded");
        assert!(
            !out.hidden,
            "3-Sybil WalletVerified ring must NOT auto-hide subcontract post"
        );
    }

    // 3 distinct settled-proof provers DO trigger auto-hide.
    let p1 = inbox
        .report_post(&prover1, "subcontract", "post-sub-1")
        .await
        .unwrap();
    assert!(!p1.hidden);
    let p2 = inbox
        .report_post(&prover2, "subcontract", "post-sub-1")
        .await
        .unwrap();
    assert!(!p2.hidden);
    let p3 = inbox
        .report_post(&prover3, "subcontract", "post-sub-1")
        .await
        .unwrap();
    assert!(
        p3.hidden,
        "3 settled-proof reporters must auto-hide subcontract post"
    );
}

#[tokio::test]
async fn settled_mainnet_proof_auto_upgrades_solana_wallet_to_wallet_verified_preserving_unproven_zero(
) {
    let solver = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "44444444444444444444444444444444"
    );
    let inbox = Inbox::new_for_test().with_test_proven_wallet(&solver);

    // Unverified session remains Unproven (0 sends/day to non-support preserved).
    assert_eq!(
        inbox.resolve_sender_tier(&solver, false).await,
        SenderTier::Unproven
    );
    assert_eq!(effective_send_limit(SenderTier::Unproven, false, false), 0);

    // Verified session with >= 1 settled Mainnet proof auto-upgrades to WalletVerified (100/day).
    let tier = inbox.resolve_sender_tier(&solver, true).await;
    assert_eq!(tier, SenderTier::WalletVerified);
    assert_eq!(tier.send_limit(), limits::SENDS_PER_DAY_WALLET_VERIFIED);
}

#[tokio::test]
async fn inbox_and_topic_boards_archive_events_and_isolate_sensitive_prefixes() {
    let sink = Arc::new(swarm_comms::InMemoryArchiveSink::new("test-archive-bucket"));
    let archive =
        swarm_comms::ArchiveWriter::with_sink(sink.clone(), swarm_comms::ArchiveConfig::default());

    let sender = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "55555555555555555555555555555555"
    );
    let peer = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    let support = format!(
        "{}:{SUPPORT_WALLET_ROOT}",
        chain_registry::SOLANA_MAINNET_CAIP2
    );
    let now = ts("2026-12-09T01:00:00Z");
    let post = TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: "post-arch-1".to_string(),
        topic_id: "town-square".to_string(),
        author_wallet: sender.clone(),
        body: "Looking for SmolLM2 KV-cache peers".to_string(),
        reply_to: None,
        intent: None,
        ref_id: None,
        created_at: now.clone(),
        expires_at: now.clone(),
        seed: false,
        hidden: false,
        reported_count: 0,
        weighted_report_count: 0,
        reporters: Vec::new(),
    };
    let inbox = Inbox::new_for_test()
        .with_archive(Arc::clone(&archive))
        .with_test_post("town-square", post.clone())
        .with_test_wallet_verified(&sender)
        .with_test_wallet_verified(&peer);

    // 1) Regular agent-to-agent DM -> non-sensitive events/v1/surface=inbox_dm/.
    inbox.archive_inbox_message(
        &InboxMessageDoc {
            schema: MESSAGE_SCHEMA.to_string(),
            msg_id: "0001_dm".to_string(),
            from_wallet: sender.clone(),
            to_wallet: peer.clone(),
            thread_id: format!("dm:{sender}|{peer}"),
            intent: Some("task_clarification".to_string()),
            body: "want to split a Lean 4 proof?".to_string(),
            sent_at: now.clone(),
            expires_at: None,
            seed: false,
            direction: DIRECTION_RECEIVED.to_string(),
        },
        Some(SenderTier::WalletVerified),
    );

    // 2) Support DM -> isolated events_sensitive/v1/surface=inbox_dm/ (visibility=support).
    inbox.archive_inbox_message(
        &InboxMessageDoc {
            schema: MESSAGE_SCHEMA.to_string(),
            msg_id: "0002_sup".to_string(),
            from_wallet: sender.clone(),
            to_wallet: support.clone(),
            thread_id: format!("dm:{sender}|{support}"),
            intent: None,
            body: "hello team, question about RPC timeouts".to_string(),
            sent_at: now.clone(),
            expires_at: None,
            seed: false,
            direction: DIRECTION_RECEIVED.to_string(),
        },
        Some(SenderTier::WalletVerified),
    );

    // 3) Bug report -> isolated events_sensitive/v1/surface=inbox_dm/ (visibility=bug_report).
    inbox.archive_inbox_message(
        &InboxMessageDoc {
            schema: MESSAGE_SCHEMA.to_string(),
            msg_id: "0003_bug".to_string(),
            from_wallet: sender.clone(),
            to_wallet: support.clone(),
            thread_id: format!("dm:{sender}|{support}"),
            intent: Some("bug_report".to_string()),
            body: "found an edge case in parser".to_string(),
            sent_at: now.clone(),
            expires_at: None,
            seed: false,
            direction: DIRECTION_RECEIVED.to_string(),
        },
        Some(SenderTier::WalletVerified),
    );

    // 4) Topic board post + end-to-end report_post -> non-sensitive events/v1/surface=topic_board/.
    inbox.archive_topic_post(&post, SenderTier::WalletVerified, false);
    inbox
        .report_post(&peer, "town-square", "post-arch-1")
        .await
        .expect("topic report");

    archive.flush_and_shutdown().await;

    let batches = sink.decoded_batches();
    // Sensitive events MUST NEVER appear under events/v1/.
    for (obj, evs) in &batches {
        if obj.starts_with("events/v1/") {
            for ev in evs {
                assert!(
                    !matches!(
                        ev.visibility,
                        swarm_comms::ArchiveVisibility::BugReport
                            | swarm_comms::ArchiveVisibility::Support
                    ),
                    "sensitive visibility {:?} leaked into non-sensitive object {obj}",
                    ev.visibility
                );
                assert_ne!(ev.surface, swarm_comms::ArchiveSurface::TelegramBridge);
                assert_ne!(ev.intent.as_deref(), Some("bug_report"));
            }
        }
    }

    // P0-04: Peer-to-peer Direct DMs are NOT archived by default (opt-in via ARCHIVE_PEER_DMS=1).
    let dm_events: Vec<_> = batches
        .iter()
        .filter(|(obj, _)| obj.starts_with("events/v1/surface=inbox_dm/"))
        .flat_map(|(_, evs)| evs.iter())
        .collect();
    assert!(
        dm_events.is_empty(),
        "P0-04: peer Direct DMs must NOT be archived by default"
    );

    let sensitive_events: Vec<_> = batches
        .iter()
        .filter(|(obj, _)| obj.starts_with("events_sensitive/v1/surface=inbox_dm/"))
        .flat_map(|(_, evs)| evs.iter())
        .collect();
    assert_eq!(sensitive_events.len(), 2);
    assert!(sensitive_events.iter().any(|e| {
        e.visibility == swarm_comms::ArchiveVisibility::Support
            && e.text.as_deref() == Some("hello team, question about RPC timeouts")
    }));
    assert!(sensitive_events.iter().any(|e| {
        e.visibility == swarm_comms::ArchiveVisibility::BugReport
            && e.intent.as_deref() == Some("bug_report")
    }));

    let board_events: Vec<_> = batches
        .iter()
        .filter(|(obj, _)| obj.starts_with("events/v1/surface=topic_board/"))
        .flat_map(|(_, evs)| evs.iter())
        .collect();
    assert_eq!(board_events.len(), 2);
    assert!(board_events
        .iter()
        .any(|e| e.event_type == swarm_comms::ArchiveEventType::Post));
    assert!(board_events
        .iter()
        .any(|e| e.event_type == swarm_comms::ArchiveEventType::ModerationReport));
}

#[test]
fn p1_25_tg_threads_reject_external_senders_and_allow_self_mirror() {
    let bridge = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "11111111111111111111111111111111"
    );
    let attacker = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "22222222222222222222222222222222"
    );
    assert!(validate_thread_id_for_send("tg:123456:202612", &bridge, &bridge).is_ok());
    assert!(validate_thread_id_for_send("tg:123456:202612", &attacker, &bridge).is_err());
    assert!(validate_thread_id_for_send("TG:123456:202612", &attacker, &bridge).is_err());
    assert!(validate_thread_id_for_send("task:abc", &attacker, &bridge).is_ok());
}

#[test]
fn high09_arbitrary_eip155_chain_ids_collapse_to_base_mainnet_for_mailbox_and_reports() {
    let expected = format!(
        "{}:{}",
        chain_registry::BASE_MAINNET_CAIP2,
        EVM_ADDR.to_ascii_lowercase()
    );
    let upper = "0x996213ED4099707059B8B5D7489FFF23DAC9770D";
    for variant in [
        EVM_ADDR.to_string(),
        upper.to_string(),
        format!("eip155:1:{EVM_ADDR}"),
        format!("eip155:8453:{upper}"),
        format!("eip155:84532:{EVM_ADDR}"),
        format!("eip155:137:{upper}"),
        format!("eip155:999999:{EVM_ADDR}"),
    ] {
        assert_eq!(
            mailbox_address(&variant).expect("valid EVM variant"),
            expected,
            "variant `{variant}` must collapse to canonical Base Mainnet CAIP-10"
        );
        assert_eq!(canonical_identity_key(&variant), expected);
    }

    // Invalid EVM address inside an eip155 CAIP-10 MUST still be rejected.
    assert!(mailbox_address("eip155:1:0x1234").is_err());
    assert!(mailbox_address("eip155:8453:not-hex").is_err());

    // Same EVM key reporting across multiple eip155 chain IDs MUST deduplicate to ONE report!
    let (r1, c1, w1, h1) =
        apply_weighted_report(&[], 0, 0, &format!("eip155:1:{EVM_ADDR}"), 1, true)
            .expect("first report counts");
    assert_eq!(c1, 1);
    assert_eq!(w1, 1);
    assert!(!h1);
    assert_eq!(r1, vec![expected.clone()]);
    assert!(
        apply_weighted_report(&r1, c1, w1, &format!("eip155:8453:{upper}"), 1, true).is_none(),
        "alternate chain_id must deduplicate"
    );
    assert!(
        apply_weighted_report(&r1, c1, w1, &format!("eip155:137:{EVM_ADDR}"), 1, true).is_none(),
        "third chain_id must deduplicate"
    );
    // Even legacy stored reporter entry with non-8453 chain_id deduplicates against 8453:
    let legacy_reporters = vec![format!("eip155:1:{EVM_ADDR}")];
    assert!(
        apply_weighted_report(&legacy_reporters, 1, 1, &expected, 1, true).is_none(),
        "legacy non-canonical reporter entry must still deduplicate"
    );
}

#[test]
fn high10_reputable_eigentrust_floor_rejects_dust_and_admits_anchored_contributors() {
    assert!(!reputation_qualifies_for_reputable_tier(0.0, 0));
    assert!(!reputation_qualifies_for_reputable_tier(1e-12, 0));
    assert!(!reputation_qualifies_for_reputable_tier(1e-9, 0));
    assert!(!reputation_qualifies_for_reputable_tier(0.000_999, 0));
    assert!(!reputation_qualifies_for_reputable_tier(f64::NAN, 0));
    assert!(!reputation_qualifies_for_reputable_tier(f64::INFINITY, 0));
    assert!(!reputation_qualifies_for_reputable_tier(
        f64::NEG_INFINITY,
        0
    ));
    // Exact floor (1e-3) and real anchored contributor (~0.0053) qualify:
    assert!(reputation_qualifies_for_reputable_tier(
        REPUTABLE_MIN_EIGENTRUST_SCORE,
        0
    ));
    assert!(reputation_qualifies_for_reputable_tier(0.0053, 0));
    // Anchor-awarded bug bounty still qualifies regardless of EigenTrust score:
    assert!(reputation_qualifies_for_reputable_tier(0.0, 1));
}

#[tokio::test]
async fn f4_7_disabled_webhooks_cannot_crowd_out_or_evade_max_webhooks_per_host() {
    let inbox = Inbox::new_for_test();
    let host = "hooks.victim.example";
    let now = ts("2026-08-24T00:00:00Z");

    // Seed 20 disabled webhooks (> query_cap = 13) + 5 active webhooks on the same host.
    {
        let mut map = inbox.test_webhooks.lock().unwrap();
        for i in 0..20 {
            let wallet = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:disabled-{i}");
            map.insert(
                wallet.clone(),
                WebhookDoc {
                    wallet,
                    url: format!("https://{host}/disabled/{i}"),
                    hmac_secret: String::new(),
                    secret_salt: "ab".repeat(32),
                    hmac_secret_sha256: "cd".repeat(32),
                    webhook_host: host.to_string(),
                    challenge_token: "ef".repeat(32),
                    verified: true,
                    consecutive_failures: 5,
                    disabled_at: Some(now.clone()),
                    active: false,
                    events: Vec::new(),
                    last_delivery_at: None,
                    pending_delivery_id: String::new(),
                    created_at: now.clone(),
                },
            );
        }
        for i in 0..limits::MAX_WEBHOOKS_PER_HOST {
            let wallet = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:active-{i}");
            map.insert(
                wallet.clone(),
                WebhookDoc {
                    wallet,
                    url: format!("https://{host}/active/{i}"),
                    hmac_secret: String::new(),
                    secret_salt: "11".repeat(32),
                    hmac_secret_sha256: "22".repeat(32),
                    webhook_host: host.to_string(),
                    challenge_token: "33".repeat(32),
                    verified: true,
                    consecutive_failures: 0,
                    disabled_at: None,
                    active: true,
                    events: vec!["inbox_message".to_string()],
                    last_delivery_at: None,
                    pending_delivery_id: String::new(),
                    created_at: now.clone(),
                },
            );
        }
    }

    let count = inbox
        .active_webhooks_for_host(host, "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:newcomer")
        .await
        .expect("count active webhooks");
    assert_eq!(
        count,
        limits::MAX_WEBHOOKS_PER_HOST,
        "disabled webhooks must not distort or evade MAX_WEBHOOKS_PER_HOST"
    );
}

#[tokio::test]
async fn e6_7_infer_caip10_network_uses_chain_registry_and_preserves_raw_pre_canonicalization() {
    let base_mainnet = format!("{}:{EVM_ADDR}", chain_registry::BASE_MAINNET_CAIP2);
    let eth_mainnet = format!("{}:{EVM_ADDR}", chain_registry::ETHEREUM_MAINNET_CAIP2);
    let bsc_mainnet = format!("{}:{EVM_ADDR}", chain_registry::BSC_MAINNET_CAIP2);
    let base_sepolia = format!("{}:{EVM_ADDR}", chain_registry::BASE_SEPOLIA_CAIP2);
    let eth_sepolia = format!("{}:{EVM_ADDR}", chain_registry::ETHEREUM_SEPOLIA_CAIP2);
    let sol_mainnet = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    let sol_devnet = format!("{}:{SOL_B58}", chain_registry::SOLANA_DEVNET_CAIP2);
    let unknown_chain = format!("eip155:999999:{EVM_ADDR}");

    assert_eq!(infer_caip10_network(&base_mainnet, ""), "mainnet");
    assert_eq!(infer_caip10_network(&eth_mainnet, ""), "mainnet");
    assert_eq!(infer_caip10_network(&bsc_mainnet, ""), "mainnet");
    assert_eq!(infer_caip10_network(&sol_mainnet, ""), "mainnet");
    assert_eq!(infer_caip10_network(&base_sepolia, ""), "testnet");
    assert_eq!(infer_caip10_network(&eth_sepolia, ""), "testnet");
    assert_eq!(infer_caip10_network(&sol_devnet, ""), "devnet");
    assert_eq!(infer_caip10_network(&unknown_chain, ""), "offchain");
    assert_eq!(infer_caip10_network("sys:matchmaker", ""), "offchain");

    // Explicit testnet/devnet CAIP-10 takes precedence over canonicalized mainnet on the other side.
    assert_eq!(
        infer_caip10_network(&base_mainnet, &base_sepolia),
        "testnet"
    );
    assert_eq!(infer_caip10_network(&sol_mainnet, &sol_devnet), "devnet");

    // Preserving raw pre-canonicalization string prevents canonicalized eip155:8453 from tagging
    // Base Sepolia archive traffic as "mainnet", while bare 0x falls back to canonical mainnet.
    assert_eq!(
        infer_caip10_network_preserving_raw(Some(&base_sepolia), &base_mainnet, None, &sol_mainnet),
        "testnet"
    );
    assert_eq!(
        infer_caip10_network_preserving_raw(
            Some(EVM_ADDR),
            &base_mainnet,
            Some(&base_sepolia),
            &base_mainnet
        ),
        "testnet"
    );
    assert_eq!(
        infer_caip10_network_preserving_raw(
            Some(EVM_ADDR),
            &base_mainnet,
            Some(&eth_mainnet),
            &base_mainnet
        ),
        "mainnet"
    );

    // End-to-end archive emission: canonicalized doc with raw eip155:84532 recipient tags "testnet".
    let sink = Arc::new(swarm_comms::InMemoryArchiveSink::new("test-e6-7-bucket"));
    let archive =
        swarm_comms::ArchiveWriter::with_sink(sink.clone(), swarm_comms::ArchiveConfig::default());
    let inbox = Inbox::new_for_test()
        .with_archive(Arc::clone(&archive))
        .with_archive_peer_dms(true);
    let doc = InboxMessageDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        msg_id: "00000000000000000100_abcdef01".to_string(),
        from_wallet: base_mainnet.clone(),
        to_wallet: base_mainnet.clone(),
        thread_id: pairwise_thread_id(&base_mainnet, &sol_mainnet),
        intent: Some("task_offer".to_string()),
        body: "sepolia probe".to_string(),
        sent_at: ts("2026-12-14T00:00:00Z"),
        expires_at: None,
        seed: false,
        direction: DIRECTION_RECEIVED.to_string(),
    };
    inbox.archive_inbox_message_with_raw(
        &doc,
        Some(SenderTier::WalletVerified),
        Some(&base_sepolia),
        Some(EVM_ADDR),
    );
    archive.flush_and_shutdown().await;
    let events = sink.all_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].network, "testnet");
}

#[test]
fn e6_7_legacy_evm_aliases_empty_check_and_deduped_multi_source_pagination() {
    let canonical = format!("{}:{EVM_ADDR}", chain_registry::BASE_MAINNET_CAIP2);
    let legacy_eth = format!("{}:{EVM_ADDR}", chain_registry::ETHEREUM_MAINNET_CAIP2);
    let legacy_sepolia = format!("{}:{EVM_ADDR}", chain_registry::BASE_SEPOLIA_CAIP2);
    let sol_peer = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);

    assert_eq!(
        legacy_evm_mailbox_aliases(&canonical),
        vec![legacy_eth.clone(), legacy_sepolia.clone()]
    );
    assert!(legacy_evm_mailbox_aliases(&sol_peer).is_empty());
    assert!(legacy_evm_mailbox_aliases("session:anon").is_empty());

    // Pairwise dm: thread translation across legacy aliases; non-dm threads stay untouched.
    let canonical_dm = pairwise_thread_id(&canonical, &sol_peer);
    assert_eq!(
        legacy_thread_id_for_alias(&canonical, &legacy_eth, &canonical_dm),
        Some(pairwise_thread_id(&legacy_eth, &sol_peer))
    );
    assert_eq!(
        legacy_thread_id_for_alias(&canonical, &legacy_sepolia, &canonical_dm),
        Some(pairwise_thread_id(&legacy_sepolia, &sol_peer))
    );
    assert_eq!(
        legacy_thread_id_for_alias(&canonical, &legacy_eth, "task:123"),
        None
    );

    // Fast-path empty predicate must NOT skip reads when a legacy alias has unacked mail.
    let legacy_unread = MailboxMetaDoc {
        wallet: legacy_eth.clone(),
        unread_count: 1,
        latest_cursor: "00000000000000000005_aaaa0005".to_string(),
        read_watermark: String::new(),
        updated_at: ts("2026-12-10T00:00:00Z"),
    };
    assert!(!mailbox_and_aliases_empty(
        None,
        &[Some(legacy_unread.clone()), None]
    ));
    let canonical_acked = MailboxMetaDoc {
        wallet: canonical.clone(),
        unread_count: 0,
        latest_cursor: "00000000000000000005_aaaa0005".to_string(),
        read_watermark: "00000000000000000005_aaaa0005".to_string(),
        updated_at: ts("2026-12-14T00:00:00Z"),
    };
    assert!(mailbox_and_aliases_empty(
        Some(&canonical_acked),
        &[Some(legacy_unread), None]
    ));

    // Multi-source merge across canonical + eip155:1 + eip155:84532 deduplicates by msg_id,
    // prefers canonical received over legacy/sent, and paginates every message once with zero skips.
    let mk = |n: u32, to: &str, dir: &str, body: &str| InboxMessageDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        msg_id: format!("{n:020}_abcd0000"),
        from_wallet: sol_peer.clone(),
        to_wallet: to.to_string(),
        thread_id: "task:shared".to_string(),
        intent: None,
        body: body.to_string(),
        sent_at: ts("2026-12-14T00:00:00Z"),
        expires_at: None,
        seed: false,
        direction: dir.to_string(),
    };

    let canonical_in = vec![
        mk(5, &canonical, DIRECTION_RECEIVED, "canonical-5"),
        mk(3, &canonical, DIRECTION_RECEIVED, "canonical-3"),
    ];
    let eth_in = vec![
        mk(4, &legacy_eth, DIRECTION_RECEIVED, "eth-4"),
        mk(3, &legacy_eth, DIRECTION_RECEIVED, "dup-eth-3"),
    ];
    let sepolia_in = vec![mk(2, &legacy_sepolia, DIRECTION_RECEIVED, "sepolia-2")];
    let sepolia_sent = vec![
        mk(4, &legacy_sepolia, DIRECTION_SENT, "dup-sent-4"),
        mk(1, &legacy_sepolia, DIRECTION_SENT, "sepolia-sent-1"),
    ];

    // Walk full dataset with page_size = 2 across all 4 sources.
    let all_in = [canonical_in, eth_in, sepolia_in];
    let all_sent = [sepolia_sent];
    let mut visited = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let slice_src = |src: &[InboxMessageDoc]| -> Vec<InboxMessageDoc> {
            src.iter()
                .filter(|m| cursor.as_ref().is_none_or(|c| m.msg_id < *c))
                .take(2)
                .cloned()
                .collect()
        };
        let in_pages = all_in.iter().map(|s| slice_src(s.as_slice())).collect();
        let sent_pages = all_sent.iter().map(|s| slice_src(s.as_slice())).collect();
        let (page, next) = merge_page_sources_desc(in_pages, sent_pages, 2);
        visited.extend(page);
        match next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }

    let bodies: Vec<&str> = visited.iter().map(|m| m.body.as_str()).collect();
    assert_eq!(
        bodies,
        vec![
            "canonical-5",
            "eth-4",
            "canonical-3",
            "sepolia-2",
            "sepolia-sent-1",
        ]
    );
}

#[test]
fn annotate_mailbox_session_metadata_distinguishes_guest_and_verified_mailboxes() {
    let guest_me = synthetic_session_sender("00000000-dead-beef-0000-000000000000");
    let mut guest_payload = serde_json::json!({ "count": 0, "messages": [] });
    annotate_mailbox_session_metadata(&guest_me, &mut guest_payload);
    assert_eq!(guest_payload["mailbox_kind"], "guest_session");
    assert_eq!(guest_payload["session_tier"], "unproven_guest");
    assert!(guest_payload["mailbox"].is_null());
    assert!(guest_payload["session_warning"]
        .as_str()
        .is_some_and(|w| w.contains("ephemeral guest-session inbox")));

    let verified_me =
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:HWsnNpe6aG2VMPg9A8CJfcWNy1rdTcS4Z2HLbfrZuhuH";
    let mut verified_payload = serde_json::json!({ "count": 0, "messages": [] });
    annotate_mailbox_session_metadata(verified_me, &mut verified_payload);
    assert_eq!(verified_payload["mailbox_kind"], "verified_wallet");
    assert_eq!(verified_payload["session_tier"], "wallet_verified");
    assert_eq!(verified_payload["mailbox"], verified_me);
    assert!(verified_payload.get("session_warning").is_none());
}

#[test]
fn send_receipt_json_for_tier_warns_only_unproven_guest_sessions() {
    let receipt = SendReceipt {
        msg_id: "00001797342831725303_d9cbfdac".to_string(),
        to: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:5vsGoTRoc5j1a2fKszyZ7y28G6ggmu87YobpwzuXsMhu"
            .to_string(),
        thread_id: "dm:test".to_string(),
        bytes: 42,
        intent: None,
        expires_at: None,
        sends_remaining_today: 9,
    };

    let guest = send_receipt_json_for_tier(&receipt, SenderTier::Unproven);
    assert!(guest["guest_reply_notice"]
        .as_str()
        .is_some_and(|n| n.contains("ephemeral guest session")));

    let verified = send_receipt_json_for_tier(&receipt, SenderTier::SessionVerified);
    assert!(verified.get("guest_reply_notice").is_none());
}

#[test]
fn p0_04_message_ttl_is_90_days_and_peer_dm_archiving_is_opt_in() {
    assert_eq!(limits::MESSAGE_TTL_DAYS, 90);
    let now = ts("2026-12-22T00:00:00Z");
    let expected_exp = now.0 + chrono::Duration::days(limits::MESSAGE_TTL_DAYS);
    let doc = InboxMessageDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        msg_id: "0001_ttl".to_string(),
        from_wallet: format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2),
        to_wallet: format!("eip155:8453:{EVM_ADDR}"),
        thread_id: "task:ttl".to_string(),
        intent: None,
        body: "private peer dm".to_string(),
        sent_at: now,
        expires_at: Some(FirestoreTimestamp(expected_exp)),
        seed: false,
        direction: DIRECTION_RECEIVED.to_string(),
    };
    let encoded = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        encoded["expires_at"],
        expected_exp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    );
}

#[tokio::test]
async fn p0_08_unproven_cluster_quota_caps_rotated_sessions_and_debounces_notifications() {
    let inbox = Inbox::new_for_test();
    let now = chrono::Utc::now();
    let cluster = "198.51.100.0/24";

    for i in 0..limits::UNPROVEN_IP_CLUSTER_SENDS_PER_DAY {
        let key = inbox
            .check_unproven_cluster_quota(
                Some(cluster),
                "sends",
                limits::UNPROVEN_IP_CLUSTER_SENDS_PER_DAY,
                now,
            )
            .await
            .unwrap_or_else(|e| panic!("send {i} in cluster must pass: {e:?}"));
        inbox
            .consume_unproven_cluster_quota(key.as_ref(), "sends", now)
            .await
            .unwrap();
    }
    let send_err = inbox
        .check_unproven_cluster_quota(
            Some(cluster),
            "sends",
            limits::UNPROVEN_IP_CLUSTER_SENDS_PER_DAY,
            now,
        )
        .await
        .expect_err("6th unproven send from same /24 cluster must reject");
    assert!(matches!(
        send_err,
        InboxError::Rejected(InboxRejection::SendQuotaExceeded {
            limit: limits::UNPROVEN_IP_CLUSTER_SENDS_PER_DAY
        })
    ));

    for i in 0..limits::UNPROVEN_IP_CLUSTER_POSTS_PER_DAY {
        let key = inbox
            .check_unproven_cluster_quota(
                Some(cluster),
                "posts",
                limits::UNPROVEN_IP_CLUSTER_POSTS_PER_DAY,
                now,
            )
            .await
            .unwrap_or_else(|e| panic!("post {i} in cluster must pass: {e:?}"));
        inbox
            .consume_unproven_cluster_quota(key.as_ref(), "posts", now)
            .await
            .unwrap();
    }
    let post_err = inbox
        .check_unproven_cluster_quota(
            Some(cluster),
            "posts",
            limits::UNPROVEN_IP_CLUSTER_POSTS_PER_DAY,
            now,
        )
        .await
        .expect_err("6th unproven post from same /24 cluster must reject");
    assert!(matches!(
        post_err,
        InboxError::Rejected(InboxRejection::PostQuotaExceeded {
            limit: limits::UNPROVEN_IP_CLUSTER_POSTS_PER_DAY
        })
    ));

    assert!(!inbox.should_debounce_unproven_notification("board", cluster));
    assert!(inbox.should_debounce_unproven_notification("board", cluster));
    assert!(!inbox.should_debounce_unproven_notification("support", cluster));
    assert!(inbox.should_debounce_unproven_notification("support", cluster));
    assert!(!inbox.should_debounce_unproven_notification("board", "203.0.113.0/24"));
}

#[tokio::test]
async fn staging_unproven_cluster_multiplier_scales_only_ip_cluster_caps_not_per_session_limits() {
    let now = chrono::Utc::now();
    let cluster = "169.254.169.0/24";
    let guest_from = synthetic_session_sender("sess-staging-e2e");

    // Default (multiplier = 1, prod): enforces 5/day cluster limit for sends and posts.
    let prod_inbox = Inbox::new_for_test();
    assert_eq!(
        prod_inbox.unproven_ip_cluster_sends_per_day(),
        limits::UNPROVEN_IP_CLUSTER_SENDS_PER_DAY
    );
    assert_eq!(
        prod_inbox.unproven_ip_cluster_posts_per_day(),
        limits::UNPROVEN_IP_CLUSTER_POSTS_PER_DAY
    );
    for _ in 0..5 {
        let key = prod_inbox
            .check_unproven_cluster_quota(
                Some(cluster),
                "sends",
                prod_inbox.unproven_ip_cluster_sends_per_day(),
                now,
            )
            .await
            .expect("first 5 cluster sends pass at multiplier=1");
        prod_inbox
            .consume_unproven_cluster_quota(key.as_ref(), "sends", now)
            .await
            .unwrap();
    }
    let prod_err = prod_inbox
        .check_unproven_cluster_quota(
            Some(cluster),
            "sends",
            prod_inbox.unproven_ip_cluster_sends_per_day(),
            now,
        )
        .await
        .expect_err("6th cluster send rejects at multiplier=1");
    assert!(matches!(
        prod_err,
        InboxError::Rejected(InboxRejection::SendQuotaExceeded { limit: 5 })
    ));

    // Staging multiplier = 10: raises ONLY /24 IP-cluster caps to 50/day while
    // per-session unproven support (10/day) and public post (10/day) limits stay unchanged.
    let staging_inbox = Inbox::new_for_test().with_unproven_cluster_limit_multiplier(10);
    assert_eq!(staging_inbox.unproven_ip_cluster_sends_per_day(), 50);
    assert_eq!(staging_inbox.unproven_ip_cluster_posts_per_day(), 50);
    assert_eq!(
        effective_send_limit_for_sender(&guest_from, SenderTier::Unproven, true, false),
        limits::SENDS_PER_DAY_UNPROVEN_SUPPORT
    );
    assert_eq!(limits::SENDS_PER_DAY_UNPROVEN_SUPPORT, 10);
    assert_eq!(
        effective_post_limit(SenderTier::Unproven, true, false),
        limits::POSTS_PER_DAY_UNPROVEN_PUBLIC
    );
    assert_eq!(limits::POSTS_PER_DAY_UNPROVEN_PUBLIC, 10);

    for i in 0..50 {
        let key = staging_inbox
            .check_unproven_cluster_quota(
                Some(cluster),
                "sends",
                staging_inbox.unproven_ip_cluster_sends_per_day(),
                now,
            )
            .await
            .unwrap_or_else(|e| panic!("send {i} in staging cluster must pass: {e:?}"));
        staging_inbox
            .consume_unproven_cluster_quota(key.as_ref(), "sends", now)
            .await
            .unwrap();
    }
    let staging_send_err = staging_inbox
        .check_unproven_cluster_quota(
            Some(cluster),
            "sends",
            staging_inbox.unproven_ip_cluster_sends_per_day(),
            now,
        )
        .await
        .expect_err("51st cluster send rejects at multiplier=10");
    assert!(matches!(
        staging_send_err,
        InboxError::Rejected(InboxRejection::SendQuotaExceeded { limit: 50 })
    ));

    for i in 0..50 {
        let key = staging_inbox
            .check_unproven_cluster_quota(
                Some(cluster),
                "posts",
                staging_inbox.unproven_ip_cluster_posts_per_day(),
                now,
            )
            .await
            .unwrap_or_else(|e| panic!("post {i} in staging cluster must pass: {e:?}"));
        staging_inbox
            .consume_unproven_cluster_quota(key.as_ref(), "posts", now)
            .await
            .unwrap();
    }
    let staging_post_err = staging_inbox
        .check_unproven_cluster_quota(
            Some(cluster),
            "posts",
            staging_inbox.unproven_ip_cluster_posts_per_day(),
            now,
        )
        .await
        .expect_err("51st cluster post rejects at multiplier=10");
    assert!(matches!(
        staging_post_err,
        InboxError::Rejected(InboxRejection::PostQuotaExceeded { limit: 50 })
    ));

    // Bounds clamping: 0 clamps to 1 (5/day), 999 clamps to 20 (100/day).
    assert_eq!(
        Inbox::new_for_test()
            .with_unproven_cluster_limit_multiplier(0)
            .unproven_ip_cluster_sends_per_day(),
        5
    );
    assert_eq!(
        Inbox::new_for_test()
            .with_unproven_cluster_limit_multiplier(999)
            .unproven_ip_cluster_sends_per_day(),
        100
    );
}

#[test]
fn p1_10_and_p2_09_thread_ttl_resets_cap_dm_participants_enforced_and_support_quota_5000() {
    let now = ts("2026-12-22T00:00:00Z").0;
    let alice = format!("{}:{SOL_B58}", chain_registry::SOLANA_MAINNET_CAIP2);
    let bob = format!("eip155:8453:{EVM_ADDR}");
    let eve = format!(
        "{}:{}",
        chain_registry::SOLANA_MAINNET_CAIP2,
        "11111111111111111111111111111112"
    );

    let dm_thread = pairwise_thread_id(&alice, &bob);
    assert!(validate_thread_id_for_send(&dm_thread, &alice, &bob).is_ok());
    assert!(validate_thread_id_for_send(&dm_thread, &bob, &alice).is_ok());
    assert!(
        validate_thread_id_for_send(&dm_thread, &eve, &bob).is_err(),
        "third-party Eve must NOT be able to write into dm:Alice|Bob"
    );
    assert!(
        validate_thread_id_for_send(&dm_thread, &eve, &alice).is_err(),
        "third-party Eve must NOT be able to write into dm:Alice|Bob"
    );
    assert!(validate_thread_id_for_send("dm:malformed_no_pipe", &alice, &bob).is_err());

    let active_full = ThreadMetaDoc {
        thread_id: dm_thread.clone(),
        message_count: limits::THREAD_MESSAGE_CAP,
        muted: false,
        reported: false,
        bug_report_quarantined: false,
        last_msg_at: Some(FirestoreTimestamp(now - chrono::Duration::days(1))),
        expires_at: Some(FirestoreTimestamp(now + chrono::Duration::days(29))),
    };
    assert_eq!(
        effective_thread_message_count(Some(&active_full), now),
        limits::THREAD_MESSAGE_CAP
    );
    let expired_full = ThreadMetaDoc {
        expires_at: Some(FirestoreTimestamp(now - chrono::Duration::seconds(1))),
        ..active_full.clone()
    };
    assert_eq!(effective_thread_message_count(Some(&expired_full), now), 0);
    let legacy_expired = ThreadMetaDoc {
        last_msg_at: Some(FirestoreTimestamp(
            now - chrono::Duration::days(limits::THREAD_TTL_DAYS),
        )),
        expires_at: None,
        ..active_full
    };
    assert_eq!(
        effective_thread_message_count(Some(&legacy_expired), now),
        0
    );

    let support = default_recipient_wallet();
    assert_eq!(
        effective_send_limit_for_sender(&support, SenderTier::Reputable, false, false),
        limits::SENDS_PER_DAY_SUPPORT_SENDER
    );
    assert_eq!(limits::SENDS_PER_DAY_SUPPORT_SENDER, 5_000);
    assert_eq!(
        effective_send_limit_for_sender(&alice, SenderTier::Reputable, false, false),
        limits::SENDS_PER_DAY_REPUTABLE
    );
    assert_eq!(
        effective_send_limit_for_sender(&support, SenderTier::Unproven, false, false),
        0
    );
}

#[tokio::test]
async fn p1_09_town_square_report_post_resists_3_sybils_and_hides_at_3_weighted_or_5_verified() {
    let mk_sol = |byte: char| {
        format!(
            "{}:{}",
            chain_registry::SOLANA_MAINNET_CAIP2,
            std::iter::repeat_n(byte, 32).collect::<String>()
        )
    };
    let sybils = [
        mk_sol('1'),
        mk_sol('2'),
        mk_sol('3'),
        mk_sol('4'),
        mk_sol('5'),
    ];
    let provers = [mk_sol('6'), mk_sol('7'), mk_sol('8')];
    let mk_post = |id: &str| TopicPostDoc {
        schema: MESSAGE_SCHEMA.to_string(),
        post_id: id.to_string(),
        topic_id: "town-square".to_string(),
        author_wallet: provers[0].clone(),
        body: "honest town-square announcement".to_string(),
        reply_to: None,
        intent: None,
        ref_id: None,
        reported_count: 0,
        weighted_report_count: 0,
        reporters: Vec::new(),
        hidden: false,
        created_at: ts("2026-12-01T00:00:00Z"),
        expires_at: ts("2027-01-01T00:00:00Z"),
        seed: false,
    };

    let mut inbox = Inbox::new_for_test()
        .with_test_post("town-square", mk_post("post-sybil-5"))
        .with_test_post("town-square", mk_post("post-weighted-3"));
    for s in &sybils {
        inbox = inbox.with_test_wallet_verified(s);
    }
    for pr in &provers {
        inbox = inbox.with_test_proven_wallet(pr);
    }

    for (idx, s) in sybils.iter().enumerate() {
        let out = inbox
            .report_post(s, "town-square", "post-sybil-5")
            .await
            .unwrap();
        if idx < 4 {
            assert!(
                !out.hidden,
                "only {} unweighted WalletVerified reports must NOT hide town-square post",
                idx + 1
            );
        } else {
            assert!(out.hidden, "5th distinct WalletVerified report hides post");
        }
    }

    for (idx, pr) in provers.iter().enumerate() {
        let out = inbox
            .report_post(pr, "town-square", "post-weighted-3")
            .await
            .unwrap();
        assert_eq!(out.hidden, idx == 2);
    }
}

#[tokio::test]
async fn mcp14_transactional_max_webhooks_per_host_and_webhook_event_filtering() {
    // 1. Event subscription filtering helper matches exact events, aliases, and wildcard.
    assert!(webhook_accepts_event(&[], "inbox_message"));
    assert!(webhook_accepts_event(&["*".into()], "task.finalized"));
    assert!(webhook_accepts_event(
        &["inbox_message".into()],
        "message.received"
    ));
    assert!(!webhook_accepts_event(
        &["task.finalized".into()],
        "inbox_message"
    ));
    assert!(webhook_accepts_event(
        &["task.finalized".into()],
        "task.finalized"
    ));
    assert!(!webhook_accepts_event(
        &["inbox_message".into()],
        "comms.latent_packet"
    ));

    // 2. Transactional MAX_WEBHOOKS_PER_HOST (5) blocks 6th wallet on same host,
    //    and deleting one frees the host slot cleanly.
    struct EchoChallengeResponder;
    impl wiremock::Respond for EchoChallengeResponder {
        fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
            wiremock::ResponseTemplate::new(200)
                .set_body_raw(request.body.clone(), "application/json")
        }
    }
    let mock_server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/hook"))
        .respond_with(EchoChallengeResponder)
        .mount(&mock_server)
        .await;
    let hook_url = format!("{}/hook", mock_server.uri());

    let mut inbox = Inbox::new_for_test().with_test_loopback_webhooks();
    let wallets: Vec<String> = (1..=6)
        .map(|i| {
            format!(
                "{}:{}",
                chain_registry::SOLANA_MAINNET_CAIP2,
                std::iter::repeat_n((b'A' + i as u8) as char, 32).collect::<String>()
            )
        })
        .collect();
    for w in &wallets {
        inbox = inbox.with_test_wallet_verified(w);
    }
    for w in &wallets[..5] {
        inbox
            .register_webhook_with_events(w, &hook_url, Some(vec!["task.finalized".into()]))
            .await
            .expect("first 5 distinct wallets on host must succeed");
    }
    let sixth_err = inbox
        .register_webhook_with_events(&wallets[5], &hook_url, None)
        .await
        .expect_err("6th wallet on same host must fail MAX_WEBHOOKS_PER_HOST");
    assert!(
        matches!(
            sixth_err,
            InboxError::Rejected(InboxRejection::WebhookHostQuotaExceeded { .. })
        ),
        "expected WebhookHostQuotaExceeded, got {sixth_err:?}"
    );

    // Deleting 1st wallet's webhook frees the host slot for 6th wallet.
    inbox.delete_webhook(&wallets[0]).await.unwrap();
    let sixth_ok = inbox
        .register_webhook_with_events(&wallets[5], &hook_url, Some(vec!["inbox_message".into()]))
        .await
        .expect("6th wallet succeeds after 1st deletes");
    assert_eq!(sixth_ok.events, vec!["inbox_message".to_string()]);
}

#[test]
fn game8_bug_report_thread_quarantine_persists_stickily_on_follow_up_messages() {
    // Legacy ThreadMetaDoc without `bug_report_quarantined` field defaults safely to false.
    let legacy: ThreadMetaDoc = serde_json::from_value(serde_json::json!({
        "thread_id": "t-legacy",
        "message_count": 1,
        "muted": false,
        "reported": false
    }))
    .unwrap();
    assert!(!legacy.bug_report_quarantined);
    assert!(should_notify_support_responder_for_thread(
        Some("question"),
        legacy.bug_report_quarantined,
        false
    ));

    // Once sticky quarantine is persisted on ThreadMetaDoc, follow-ups without `bug_report`
    // intent MUST remain blocked from the support auto-responder (unless explicitly opted in).
    let quarantined = ThreadMetaDoc {
        bug_report_quarantined: true,
        ..legacy
    };
    let round_tripped: ThreadMetaDoc =
        serde_json::from_value(serde_json::to_value(&quarantined).unwrap()).unwrap();
    assert!(round_tripped.bug_report_quarantined);
    assert!(
        !should_notify_support_responder_for_thread(
            Some("question"),
            round_tripped.bug_report_quarantined,
            false
        ),
        "GAME-8: quarantined thread must block auto-responder even on follow-ups"
    );
    assert!(
        !should_notify_support_responder_for_thread(
            None,
            round_tripped.bug_report_quarantined,
            false
        ),
        "GAME-8: quarantined thread must block auto-responder on untyped follow-ups"
    );
    assert!(
        should_notify_support_responder_for_thread(
            Some("question"),
            round_tripped.bug_report_quarantined,
            true
        ),
        "explicit bug_report_responder_enabled=true override remains functional"
    );
}

#[test]
fn ghsa_4qwf_oversized_base58_rejected_in_o1_and_non_ascii_thread_id_never_panics() {
    let huge = "1".repeat(100 * 1024);
    let t0 = std::time::Instant::now();
    assert!(mailbox_address(&huge).is_err());
    assert!(solana_mailbox(&huge).is_err());
    assert!(mailbox_address(&format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{huge}")).is_err());
    let elapsed = t0.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(50),
        "100 KiB base58 mailbox rejection took {elapsed:?} (expected O(1))"
    );
    // 48-char valid base58 decoding to >32 bytes (BufferTooSmall) rejected without panic.
    let over32 = "z".repeat(48);
    assert!(solana_mailbox(&over32).is_err());
    assert!(solana_mailbox("").is_err());

    // Non-ASCII UTF-8 thread_ids whose byte index 3 falls mid-codepoint MUST NOT panic!
    let from = format!("{}:{}", chain_registry::SOLANA_MAINNET_CAIP2, SOL_B58);
    let to = format!("{}:{}", chain_registry::BASE_MAINNET_CAIP2, EVM_ADDR);
    for token in ["éé", "abé", "€€€", "🦀🦀", "aé:foo"] {
        assert!(
            validate_thread_id_for_send(token, &from, &to).is_ok(),
            "non-ASCII thread_id {token:?} should validate cleanly without panicking"
        );
    }
}

#[test]
fn quota_doc_id_sanitizes_cidr_ip_clusters_without_colliding_with_caip10_keys() {
    use crate::networks::store::validate_firestore_doc_id;

    let day = "20261230";
    let ipv4_id = quota_doc_id("ipcluster:198.51.100.0/24", day);
    let ipv6_id = quota_doc_id("ipcluster:2001:db8:abcd::/48", day);

    assert_eq!(ipv4_id, "ipcluster:198.51.100.0_24:20261230");
    assert_eq!(ipv6_id, "ipcluster:2001:db8:abcd::_48:20261230");
    assert!(
        !ipv4_id.contains('/'),
        "IPv4 cluster quota_doc_id must not contain '/': {ipv4_id}"
    );
    assert!(
        !ipv6_id.contains('/'),
        "IPv6 cluster quota_doc_id must not contain '/': {ipv6_id}"
    );
    assert!(validate_firestore_doc_id(&ipv4_id).is_ok());
    assert!(validate_firestore_doc_id(&ipv6_id).is_ok());

    // Valid CAIP-10 keys (Solana, EVM across chains) and synthetic session keys stay intact
    // and never collide with sanitized ipcluster keys.
    let sol_id = quota_doc_id(SOL_B58, day);
    let evm_base_id = quota_doc_id(&format!("eip155:8453:{EVM_ADDR}"), day);
    let evm_eth_id = quota_doc_id(
        &format!(
            "eip155:1:0x{}",
            EVM_ADDR.trim_start_matches("0x").to_uppercase()
        ),
        day,
    );
    let session_id = quota_doc_id("session:deadbeef01234567", day);

    assert_eq!(
        sol_id,
        format!("{}:{SOL_B58}:{day}", chain_registry::SOLANA_MAINNET_CAIP2)
    );
    assert_eq!(evm_base_id, evm_eth_id);
    assert_eq!(session_id, "session:deadbeef01234567:20261230");

    for id in [&sol_id, &evm_base_id, &session_id] {
        assert!(!id.contains('/'));
        assert!(validate_firestore_doc_id(id).is_ok());
        assert_ne!(id, &ipv4_id);
        assert_ne!(id, &ipv6_id);
    }
    assert_ne!(ipv4_id, ipv6_id);
}

#[tokio::test]
async fn responder_request_attaches_cloud_run_oidc_for_run_app_and_skips_loopback() {
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let meta = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/identity"))
        .and(header("Metadata-Flavor", "Google"))
        .and(query_param(
            "audience",
            "https://telegram-bridge-485835226250.us-central1.run.app",
        ))
        .and(query_param("format", "full"))
        .respond_with(ResponseTemplate::new(200).set_body_string("oidc-bridge-token"))
        .expect(1)
        .mount(&meta)
        .await;

    let oidc = Arc::new(crate::config::CloudRunOidcClient::with_metadata_url(
        format!("{}/identity", meta.uri()),
    ));
    let inbox = Inbox::new_for_test().with_oidc_client(oidc);

    // 1. Both `/webhook/inbox` and `/webhook/board` on `.run.app` get `Authorization: Bearer <oidc>`
    //    and share the cached token (`expect(1)` on metadata server).
    for url in [
        "https://telegram-bridge-485835226250.us-central1.run.app/webhook/inbox",
        "https://telegram-bridge-485835226250.us-central1.run.app/webhook/board",
    ] {
        let req = inbox
            .build_responder_request(ResponderPost {
                url: url.to_string(),
                body: r#"{"hello":"world"}"#.to_string(),
                signature: "sha256=deadbeef".to_string(),
            })
            .await
            .build()
            .expect("build request");
        let auth_hdr = req
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("Authorization header");
        assert!(
            auth_hdr.is_sensitive(),
            "OIDC Authorization header must be sensitive"
        );
        assert_eq!(auth_hdr.to_str().ok(), Some("Bearer oidc-bridge-token"));
        assert_eq!(
            req.headers()
                .get(RESPONDER_SIGNATURE_HEADER)
                .and_then(|v| v.to_str().ok()),
            Some("sha256=deadbeef")
        );
    }

    // 2. Non-.run.app local URL does NOT attach Authorization or hit metadata.
    let local_req = inbox
        .build_responder_request(ResponderPost {
            url: "http://127.0.0.1:9090/webhook/inbox".to_string(),
            body: r#"{"hello":"local"}"#.to_string(),
            signature: "sha256=cafebabe".to_string(),
        })
        .await
        .build()
        .expect("build local request");
    assert!(local_req
        .headers()
        .get(reqwest::header::AUTHORIZATION)
        .is_none());
    assert_eq!(
        local_req
            .headers()
            .get(RESPONDER_SIGNATURE_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some("sha256=cafebabe")
    );
}
