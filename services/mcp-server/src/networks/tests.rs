use super::*;
use crate::comms::{CommsService, SendRoomTextRequest};
use crate::inbox::Inbox;
use crate::networks::crypto::{
    canonical_ciphertext_aad, canonical_ciphertext_aad_v, ciphertext_sender_sig_message,
    epoch_manifest_message, key_binding_message, verify_caip10_signature,
    wrapped_keys_manifest_sha256,
};
use crate::networks::http::{networks_router, NetworksHttpState};
use crate::session_binding::{McpSessionBinding, VerifiedWallet};
use axum::http::{header, StatusCode};
use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use std::collections::BTreeMap;
use std::sync::Arc;
use swarm_comms::{
    ArchiveConfig, ArchiveWriter, DisabledLatentBlobStorage, HubFrame, InMemoryArchiveSink,
    RealtimeHub,
};

fn test_sol_keypair(seed_byte: u8) -> (SigningKey, String, String) {
    let sk = SigningKey::from_bytes(&[seed_byte; 32]);
    let pk_b58 = bs58::encode(sk.verifying_key().as_bytes()).into_string();
    let caip10 = crate::inbox::mailbox_address(&pk_b58).unwrap();
    (sk, pk_b58, caip10)
}

fn sign_sol(sk: &SigningKey, msg: &str) -> String {
    let sig = sk.sign(msg.as_bytes());
    bs58::encode(sig.to_bytes()).into_string()
}

#[allow(clippy::type_complexity)]
fn make_test_env() -> (
    Arc<PrivateNetworkService>,
    Arc<Inbox>,
    Arc<CommsService>,
    Arc<RealtimeHub>,
    Arc<InMemoryArchiveSink>,
    Arc<ArchiveWriter>,
) {
    let inbox = Arc::new(Inbox::new_for_test());
    let hub = Arc::new(RealtimeHub::new());
    let sink = Arc::new(InMemoryArchiveSink::new("test-archive-bucket"));
    let archive = ArchiveWriter::with_sink(
        Arc::clone(&sink) as Arc<dyn swarm_comms::ArchiveSink>,
        ArchiveConfig::default(),
    );
    let comms = Arc::new(
        CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&hub),
            Arc::new(DisabledLatentBlobStorage),
        )
        .with_archive(Arc::clone(&archive)),
    );
    let networks = Arc::new(PrivateNetworkService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&comms),
        Arc::clone(&hub),
    ));
    (networks, inbox, comms, hub, sink, archive)
}

#[tokio::test]
async fn server_acl_full_lifecycle_idor_cas_whispers_and_revocation() {
    let (nets, inbox, _comms, hub, sink, archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(11);
    let (_sk_b, _pub_b, _caip_b) = test_sol_keypair(22);
    let evm_b_mixed = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf01";
    let evm_b_caip = crate::inbox::mailbox_address(evm_b_mixed).unwrap();
    let (_sk_c, pub_c, caip_c) = test_sol_keypair(33);

    // Promote A to WalletVerified so it gets durable limits.
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    // 1. A creates a private network with extra #intel channel + inline single-use invite.
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Alpha Provers".into(),
                description: Some("Private Lean 4 swarm".into()),
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec!["intel".into()],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: Some("coordinator".into()),
                owner_capabilities: vec!["lean4-v8".into()],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: Some(evm_b_mixed.into()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            Some("198.51.100.0/24"),
        )
        .await
        .unwrap();

    let net_id = created.network.net_id.clone();
    assert!(net_id.starts_with("pnet_"));
    assert_eq!(created.channels.len(), 2);
    let invite_token = created.invite.as_ref().unwrap().invite_token.clone();
    assert!(invite_token.starts_with("sni_"));

    // 2. Outsider C gets uniform 404 anti-oracle everywhere (cannot probe existence or redeem B's invite).
    assert!(matches!(
        nets.get_network_detail(&pub_c, &net_id).await,
        Err(NetworkError::NotFound)
    ));
    assert!(matches!(
        nets.read_entries(&pub_c, &net_id, "general", None, None, None, None)
            .await,
        Err(NetworkError::NotFound)
    ));
    assert!(matches!(
        nets.join_with_invite(
            &pub_c,
            JoinNetworkRequest {
                invite_token: invite_token.clone(),
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
    assert!(matches!(
        nets.get_network_detail(&pub_c, "pnet_ffffffffffffffffffffffffffffffff")
            .await,
        Err(NetworkError::NotFound)
    ));

    // 3. B ($0-SOL SessionVerified EVM mixed-case) redeems invite and joins.
    let joined = nets
        .join_with_invite(
            evm_b_mixed,
            JoinNetworkRequest {
                invite_token: invite_token.clone(),
                alias: Some("worker-b".into()),
                capabilities: vec!["tactic-fuzzer".into()],
            },
            None,
        )
        .await
        .unwrap();
    assert!(joined.joined);
    assert_eq!(joined.network.member_count, 2);

    // Replaying the single-use invite fails with uniform 404.
    assert!(matches!(
        nets.join_with_invite(
            &pub_c,
            JoinNetworkRequest {
                invite_token: invite_token.clone(),
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // 4. Subscribe A and B on RealtimeHub `pnet:<net_id>` and verify live push + whisper isolation.
    let (_tx_a, mut rx_a) = hub.connect(&caip_a, std::iter::empty());
    let (_tx_b, mut rx_b) = hub.connect(&evm_b_caip, std::iter::empty());
    let (_tx_c, mut rx_c) = hub.connect(&caip_c, std::iter::empty());
    let hub_key = format!("pnet:{net_id}");
    hub.subscribe(&caip_a, &hub_key);
    hub.subscribe(&evm_b_caip, &hub_key);
    // Simulate a stale/unauthorized subscriber on C — MUST get pruned & receive 0 frames!
    hub.subscribe(&caip_c, &hub_key);

    // A posts with BiDi override char (stripped!) + delivery_key idempotency.
    let posted = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "intel",
            PublishEntryRequest {
                kind: Some(EntryKind::Finding),
                body: Some("Lemma\u{202E}42 proved".into()),
                ciphertext_v1: None,
                tags: vec!["lean4".into()],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("idem-1".into()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(posted.body.as_deref(), Some("Lemma42 proved"));
    assert!(posted.untrusted_data);

    // Idempotent retry returns the exact same entry_id.
    let posted_dup = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "intel",
            PublishEntryRequest {
                kind: Some(EntryKind::Finding),
                body: Some("Lemma42 proved".into()),
                ciphertext_v1: None,
                tags: vec!["lean4".into()],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("idem-1".into()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(posted.entry_id, posted_dup.entry_id);

    // A and B received the live HubFrame::NetworkEvent; C received ZERO frames and was pruned.
    assert!(matches!(rx_a.try_recv(), Ok(HubFrame::NetworkEvent(_))));
    assert!(matches!(rx_b.try_recv(), Ok(HubFrame::NetworkEvent(_))));
    assert!(rx_c.try_recv().is_err());

    // B reads entries, then fast-path polls with cursor `after = posted.entry_id`.
    let page = nets
        .read_entries(
            evm_b_mixed,
            &net_id,
            "intel",
            None,
            Some(20),
            Some("lean4"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(page.count, 1);
    assert!(!page.fast_path);
    let empty_poll = nets
        .read_entries(
            evm_b_mixed,
            &net_id,
            "intel",
            Some(&posted.entry_id),
            Some(20),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(empty_poll.count, 0);
    assert!(empty_poll.fast_path);

    // 5. Shared CAS KV memory: atomic claim (`expected_version = 0`) + conflict `409` + prefix metadata list.
    let kv1 = nets
        .put_kv(
            evm_b_mixed,
            &net_id,
            "tasks/lemma-42",
            PutKvRequest {
                value: Some(serde_json::json!({ "owner": "worker-b" })),
                ciphertext_v1: None,
                tags: vec!["lease".into()],
                expected_version: Some(0),
                ttl_secs: Some(600),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(kv1.version, 1);

    // Conflicting claim from A with `expected_version = 0` gets 409 `version_conflict`.
    let conflict = nets
        .put_kv(
            &pub_a,
            &net_id,
            "tasks/lemma-42",
            PutKvRequest {
                value: Some(serde_json::json!({ "owner": "coordinator" })),
                ciphertext_v1: None,
                tags: vec![],
                expected_version: Some(0),
                ttl_secs: Some(600),
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), "version_conflict");

    let list_kv = nets
        .list_kv_metadata(&pub_a, &net_id, Some("tasks/"), Some(10))
        .await
        .unwrap();
    assert_eq!(list_kv.count, 1);
    assert_eq!(list_kv.items[0].version, 1);

    // 6. Member B cannot kick Owner A (privilege escalation blocked -> 403).
    assert!(matches!(
        nets.remove_member(evm_b_mixed, &net_id, &pub_a).await,
        Err(NetworkError::ForbiddenRole(_))
    ));

    // 7. Linked zero-archive live room bridge works and archives 0 bytes!
    let live_room = nets
        .open_live_room(
            &pub_a,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(!live_room.policy.research_archive_opt_in);
    assert_eq!(
        live_room.policy.linked_net_id.as_deref(),
        Some(net_id.as_str())
    );
    _comms
        .send_room_text(
            &caip_a,
            SendRoomTextRequest {
                room_id: live_room.room_id.clone(),
                text: "ephemeral private neuralese session note".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .unwrap();

    // 8. Owner A kicks B -> immediate REST 404 + ZERO post-kick WS frames to B!
    while rx_a.try_recv().is_ok() {}
    while rx_b.try_recv().is_ok() {}
    nets.remove_member(&pub_a, &net_id, evm_b_mixed)
        .await
        .unwrap();
    // Drain any remove notification on A; B must have received ZERO frames after kick.
    while rx_a.try_recv().is_ok() {}
    assert!(rx_b.try_recv().is_err());

    // Post-kick entry from A must deliver to A and ZERO frames to kicked B!
    nets.publish_entry(
        &pub_a,
        &net_id,
        "general",
        PublishEntryRequest {
            kind: Some(EntryKind::Note),
            body: Some("post-kick private update".into()),
            ciphertext_v1: None,
            tags: vec![],
            reply_to: None,
            target_wallets: None,
            ttl_secs: None,
            delivery_key: None,
        },
        None,
    )
    .await
    .unwrap();
    assert!(matches!(rx_a.try_recv(), Ok(HubFrame::NetworkEvent(_))));
    assert!(rx_b.try_recv().is_err());

    assert!(matches!(
        nets.get_network_detail(evm_b_mixed, &net_id).await,
        Err(NetworkError::NotFound)
    ));
    assert!(matches!(
        nets.publish_entry(
            evm_b_mixed,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: Some("post-kick attempt".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
    // Re-post from A delivers to A, ZERO frames to kicked B.
    nets.publish_entry(
        &pub_a,
        &net_id,
        "general",
        PublishEntryRequest {
            kind: None,
            body: Some("post-kick secret".into()),
            ciphertext_v1: None,
            tags: vec![],
            reply_to: None,
            target_wallets: None,
            ttl_secs: None,
            delivery_key: None,
        },
        None,
    )
    .await
    .unwrap();
    assert!(matches!(rx_a.try_recv(), Ok(HubFrame::NetworkEvent(_))));
    assert!(rx_b.try_recv().is_err());

    // 9. Zero-Archival Firewall assertion: ZERO events written to ArchiveSink!
    archive.flush_and_shutdown().await;
    assert!(
        sink.decoded_batches().is_empty(),
        "Private Networks and linked live rooms MUST write 0 objects to research archive!"
    );
    assert!(sink.copied_blobs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn e2ee_v1_rejects_plaintext_verifies_keybind_and_enforces_epoch_rotation_on_kick() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(41);
    let (sk_b, pub_b, caip_b) = test_sol_keypair(42);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    // 1. Both A and B publish wallet-signed X25519 key bindings.
    let enc_pk_a = "11".repeat(32);
    let kb_msg_a = key_binding_message(
        &caip_a,
        &enc_pk_a,
        1,
        "2026-12-26T00:00:00Z",
        "2027-12-26T00:00:00Z",
    );
    nets.put_key_binding(
        &pub_a,
        PutKeyBindingRequest {
            enc_pk_hex: enc_pk_a.clone(),
            key_version: 1,
            issued_at: "2026-12-26T00:00:00Z".into(),
            expires_at_iso: "2027-12-26T00:00:00Z".into(),
            wallet_sig: sign_sol(&sk_a, &kb_msg_a),
        },
        None,
    )
    .await
    .unwrap();

    // Forged signature signed by B for A's wallet fails closed.
    assert!(nets
        .put_key_binding(
            &pub_a,
            PutKeyBindingRequest {
                enc_pk_hex: "22".repeat(32),
                key_version: 2,
                issued_at: "2026-12-26T00:00:00Z".into(),
                expires_at_iso: "2027-12-26T00:00:00Z".into(),
                wallet_sig: sign_sol(&sk_b, &kb_msg_a),
            },
            None,
        )
        .await
        .is_err());

    // 2. A creates an e2ee_v1 network and invites B.
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Zero-Knowledge Swarm".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(2),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id.clone();
    assert!(created.network.rotation_required);
    let token = created.invite.unwrap().invite_token;
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();

    // 3. Plaintext write MUST fail with `plaintext_forbidden_in_e2ee_network`.
    let pt_err = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: Some("leaked plaintext".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(pt_err.code(), "plaintext_forbidden_in_e2ee_network");

    // 4. Publish admin-signed epoch 1 for {A, B}.
    let mut wraps_1 = BTreeMap::new();
    let sample_wrap = WrappedEpochKey {
        ephemeral_pk_hex: "11".repeat(32),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
    };
    wraps_1.insert(caip_a.clone(), sample_wrap.clone());
    wraps_1.insert(caip_b.clone(), sample_wrap.clone());
    let manifest_1 = epoch_manifest_message(&net_id, 1, &caip_a, &wraps_1);
    nets.publish_epoch(
        &pub_a,
        &net_id,
        PublishEpochRequest {
            epoch: 1,
            wrapped_keys: wraps_1,
            manifest_sig: sign_sol(&sk_a, &manifest_1),
        },
        None,
    )
    .await
    .unwrap();

    // 5. Valid sender-signed ciphertext_v1 write succeeds on epoch 1.
    let mut env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([9u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([7u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([5u8; 48]),
        aad_version: 1,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let aad = canonical_ciphertext_aad(&net_id, "channel:general", 1, &caip_a, "entry", "dk-e2ee");
    env.sender_sig = sign_sol(&sk_a, &ciphertext_sender_sig_message(&aad, &env));

    let entry = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(env.clone()),
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("dk-e2ee".into()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(entry.kind, EntryKind::Ciphertext);
    assert!(entry.body.is_none());

    // 6. Kick B -> forces `rotation_required = true`, `min_write_epoch = 2`.
    let after_kick = nets.remove_member(&pub_a, &net_id, &pub_b).await.unwrap();
    assert!(after_kick.rotation_required);
    assert_eq!(after_kick.min_write_epoch, 2);

    // Writes pinned to revoked epoch 1 MUST fail with `409 epoch_rotation_required`.
    let rot_err = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(env),
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("dk-e2ee-2".into()),
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(rot_err.code(), "epoch_rotation_required");

    // Publishing epoch 2 excluding kicked B re-opens writes.
    let mut wraps_2 = BTreeMap::new();
    wraps_2.insert(caip_a.clone(), sample_wrap);
    let manifest_2 = epoch_manifest_message(&net_id, 2, &caip_a, &wraps_2);
    nets.publish_epoch(
        &pub_a,
        &net_id,
        PublishEpochRequest {
            epoch: 2,
            wrapped_keys: wraps_2,
            manifest_sig: sign_sol(&sk_a, &manifest_2),
        },
        None,
    )
    .await
    .unwrap();
    let mut env2 = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 2,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([8u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([6u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([4u8; 48]),
        aad_version: 1,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let aad2 = canonical_ciphertext_aad(&net_id, "channel:general", 2, &caip_a, "entry", "");
    env2.sender_sig = sign_sol(&sk_a, &ciphertext_sender_sig_message(&aad2, &env2));
    nets.publish_entry(
        &pub_a,
        &net_id,
        "general",
        PublishEntryRequest {
            kind: None,
            body: None,
            ciphertext_v1: Some(env2),
            tags: vec![],
            reply_to: None,
            target_wallets: None,
            ttl_secs: None,
            delivery_key: None,
        },
        None,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn http_router_sets_no_store_headers_and_rejects_unauth_and_conflicting_headers() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let inbox_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let mcp_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let jwt_secret = "test-jwt-secret-32-bytes-minimum-len".to_string();

    let (_sk_a, pub_a, _) = test_sol_keypair(51);
    let (_sk_b, pub_b, _) = test_sol_keypair(52);
    inbox_sessions.bind("sess-b", &pub_b).await.unwrap();
    inbox_sessions
        .mark_verified("sess-b", &pub_b)
        .await
        .unwrap();
    let jwt_a =
        crate::jwt::mint_user_jwt(&VerifiedWallet::new_for_test(&pub_a), &jwt_secret).unwrap();

    let router = networks_router(Arc::new(NetworksHttpState {
        networks: nets,
        inbox_session_binding: inbox_sessions,
        mcp_session_binding: mcp_sessions,
        jwt_secret: Some(jwt_secret),
        jwt_secret_previous: None,
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base = format!("http://{addr}");
    let http = reqwest::Client::new();

    // Unauthenticated GET /v1/networks -> 401 with Cache-Control: no-store, private.
    let res = http
        .get(format!("{base}/v1/networks"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        res.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store, private"
    );
    assert_eq!(res.headers().get(header::PRAGMA).unwrap(), "no-cache");

    // Conflicting Bearer (A) + X-Inbox-Session (B) -> 400 conflicting_auth_headers.
    let res = http
        .get(format!("{base}/v1/networks"))
        .header(header::AUTHORIZATION, format!("Bearer {jwt_a}"))
        .header("x-inbox-session", "sess-b")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // Authenticated Bearer (A) -> 200 OK with Cache-Control: no-store, private.
    let res = http
        .get(format!("{base}/v1/networks"))
        .header(header::AUTHORIZATION, format!("Bearer {jwt_a}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store, private"
    );
}

#[test]
fn static_guard_networks_production_files_never_reference_archive_writer() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/networks");
    for file in [
        "mod.rs",
        "types.rs",
        "crypto.rs",
        "store.rs",
        "service.rs",
        "http.rs",
        "mcp.rs",
    ] {
        let src = std::fs::read_to_string(dir.join(file)).expect("read network source file");
        // Ignore doc comments when scanning for forbidden type/symbol references.
        let code_lines: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code_lines.contains("ArchiveWriter") && !code_lines.contains("ArchiveEvent"),
            "src/networks/{file} must NEVER reference ArchiveWriter or ArchiveEvent"
        );
    }
}

#[test]
fn cross_language_crypto_vectors_match_exactly() {
    let raw = include_str!("../../../../policies/private-networks-crypto-vectors.json");
    let v: serde_json::Value = serde_json::from_str(raw).unwrap();

    // 1. Invite hash vector
    let tok = v["invite_hash"]["sample_token"].as_str().unwrap();
    let expected_hash = v["invite_hash"]["expected_sha256_hex"].as_str().unwrap();
    assert_eq!(hash_invite_token(tok), expected_hash);

    // 2. Key-binding canonical message vector
    let kb = &v["key_binding"];
    let msg = key_binding_message(
        kb["caip10"].as_str().unwrap(),
        kb["enc_pk_hex"].as_str().unwrap(),
        kb["key_version"].as_u64().unwrap() as u32,
        kb["issued_at"].as_str().unwrap(),
        kb["expires_at_iso"].as_str().unwrap(),
    );
    assert_eq!(msg, kb["expected_message"].as_str().unwrap());

    // 3. Epoch manifest determinism & signature verify round-trip
    let em = &v["epoch_manifest"];
    let wrapped: BTreeMap<String, WrappedEpochKey> =
        serde_json::from_value(em["wrapped_keys"].clone()).unwrap();
    let digest = wrapped_keys_manifest_sha256(&wrapped);
    assert_eq!(digest.len(), 64);

    let (sk, _pk, caip) = test_sol_keypair(99);
    let m = epoch_manifest_message(
        em["net_id"].as_str().unwrap(),
        em["epoch"].as_u64().unwrap() as u32,
        &caip,
        &wrapped,
    );
    let sig = sign_sol(&sk, &m);
    assert!(verify_caip10_signature(&caip, &m, &sig).is_ok());
    assert!(verify_caip10_signature(&caip, &format!("{m}!"), &sig).is_err());
}

#[tokio::test]
async fn starter_network_cidr_ip_cluster_quota_keys_are_firestore_safe_and_enforced() {
    use crate::networks::store::validate_firestore_doc_id;

    // Regression guard: raw CIDR ip_cluster strings contain `/` which Firestore rejects.
    assert!(validate_firestore_doc_id("starter_ip:174.21.150.0/24:20261227").is_err());
    assert!(validate_firestore_doc_id("starter_ip:2001:db8:1::/48:20261227").is_err());
    assert!(validate_firestore_doc_id(".").is_err());
    assert!(validate_firestore_doc_id("..").is_err());
    assert!(validate_firestore_doc_id("__reserved__").is_err());
    assert!(validate_firestore_doc_id("").is_err());
    assert!(validate_firestore_doc_id("starter_ip:174.21.150.0_24:20261227").is_ok());
    assert!(validate_firestore_doc_id("global:20261227").is_ok());

    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk1, pub1, _) = test_sol_keypair(41);
    let (_sk2, pub2, _) = test_sol_keypair(42);
    let (_sk3, pub3, _) = test_sol_keypair(43);
    let (_sk4, pub4, _) = test_sol_keypair(44);

    // Three distinct SessionVerified wallets behind the same IPv4 /24: first 2 succeed, 3rd hits cap.
    for (i, wallet) in [&pub1, &pub2].iter().enumerate() {
        let res = nets
            .create_network(
                wallet,
                CreateNetworkRequest {
                    name: format!("Starter Net {i}"),
                    description: None,
                    privacy_mode: Some(PrivacyMode::E2eeV1),
                    channels: vec![],
                    min_tier: None,
                    min_eigentrust: None,
                    owner_alias: None,
                    owner_capabilities: vec![],
                    create_invite: None,
                    initial_invites: vec![],
                    ttl_hours: Some(24),
                },
                Some("174.21.150.0/24"),
            )
            .await;
        assert!(res.is_ok(), "starter net {i} should succeed: {res:?}");
    }

    let err = nets
        .create_network(
            &pub3,
            CreateNetworkRequest {
                name: "Starter Net 3".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            Some("174.21.150.0/24"),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "starter_network_ip_limit");

    // IPv6 /48 cluster also succeeds cleanly.
    let v6_res = nets
        .create_network(
            &pub4,
            CreateNetworkRequest {
                name: "Starter IPv6".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            Some("2001:db8:1::/48"),
        )
        .await;
    assert!(
        v6_res.is_ok(),
        "IPv6 starter net should succeed: {v6_res:?}"
    );
}

#[test]
fn firestore_doc_serde_roundtrip_all_pnet_documents() {
    use chrono::Utc;
    use firestore::{FirestoreDb, FirestoreTimestamp};

    let now = Utc::now();
    let ts = FirestoreTimestamp(now);
    let (_sk, _pk, sol_caip) = test_sol_keypair(55);
    let evm_caip = "eip155:8453:0xabcdef0123456789abcdef0123456789abcdef01".to_string();
    let net_id = "pnet_0123456789abcdef0123456789abcdef".to_string();

    let ct = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([7u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([9u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([3u8; 32]),
        aad_version: 1,
        sender_sig: "sig123".into(),
        blind_tags: vec!["a".repeat(32)],
    };

    let net_doc = PrivateNetworkDoc {
        net_id: net_id.clone(),
        name: "Serde Net".into(),
        description: "desc".into(),
        owner_wallet: sol_caip.clone(),
        owner_tier: crate::inbox::SenderTier::SessionVerified,
        privacy_mode: PrivacyMode::E2eeV1,
        min_tier: MinAdmissionTier::SessionVerified,
        min_eigentrust: Some(0.1),
        key_epoch: 1,
        min_write_epoch: 1,
        rotation_required: false,
        max_members: 8,
        max_channels: 2,
        max_kv_entries: 32,
        member_count: 2,
        membership_rev: 1,
        removed_wallets: BTreeMap::from([(evm_caip.clone(), 1)]),
        removed_wallets_evicted_rev: 0,
        channel_count: 1,
        kv_count: 1,
        notify_webhook_count: 0,
        active_invite_count: 0,
        linked_live_room_id: Some("swarm:pnet-abc".into()),
        closed: false,
        plan: "free".into(),
        plan_expires_at: None,
        created_at: ts.clone(),
        updated_at: ts.clone(),
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("private_networks/pnet_1", &net_doc).unwrap();
    let rt_net: PrivateNetworkDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_net.net_id, net_id);
    assert_eq!(rt_net.privacy_mode, PrivacyMode::E2eeV1);

    let member = NetworkMemberDoc {
        wallet: sol_caip.clone(),
        role: NetworkRole::Owner,
        alias: Some("lead".into()),
        capabilities: vec!["lean4".into()],
        notify_webhook: false,
        joined_at: ts.clone(),
        last_active_at: ts.clone(),
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_members/m1", &member).unwrap();
    let rt_mem: NetworkMemberDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_mem.wallet, sol_caip);

    let link = WalletNetworkLinkDoc {
        net_id: net_id.clone(),
        name: "Serde Net".into(),
        role: NetworkRole::Owner,
        privacy_mode: PrivacyMode::E2eeV1,
        joined_at: ts.clone(),
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_links/l1", &link).unwrap();
    let rt_link: WalletNetworkLinkDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_link.net_id, net_id);

    let ch = NetworkChannelDoc {
        slug: "general".into(),
        description: "default".into(),
        min_write_role: NetworkRole::Member,
        latest_entry_id: Some("0000000000001_0000000000000001".into()),
        latest_public_entry_id: Some("0000000000001_0000000000000001".into()),
        entry_count: 1,
        created_at: ts.clone(),
        updated_at: ts.clone(),
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_channels/general", &ch).unwrap();
    let rt_ch: NetworkChannelDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_ch.slug, "general");

    let entry = NetworkEntryDoc {
        entry_id: "0000000000001_0000000000000001".into(),
        net_id: net_id.clone(),
        channel: "general".into(),
        author_wallet: sol_caip.clone(),
        author_alias: Some("lead".into()),
        kind: EntryKind::Ciphertext,
        body: None,
        ciphertext_v1: Some(ct.clone()),
        tags: vec!["t1".into()],
        reply_to: None,
        target_wallets: Some(vec![evm_caip.clone()]),
        delivery_key_hash: Some("b".repeat(64)),
        created_at: ts.clone(),
        expires_at: ts.clone(),
        untrusted_data: true,
    };
    let d = FirestoreDb::serialize_to_doc("pnet_entries/e1", &entry).unwrap();
    let rt_entry: NetworkEntryDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_entry.ciphertext_v1, Some(ct.clone()));

    let kv_plain = NetworkKvDoc {
        key: "tasks/lemma-1".into(),
        net_id: net_id.clone(),
        value: Some(serde_json::json!({"status": "open", "steps": [1, 2, 3], "ok": true})),
        ciphertext_v1: None,
        tags: vec!["t".into()],
        byte_len: 42,
        version: 1,
        updated_by: sol_caip.clone(),
        updated_at: ts.clone(),
        expires_at: ts.clone(),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_kv/k1", &kv_plain).unwrap();
    let rt_kv_plain: NetworkKvDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_kv_plain.value, kv_plain.value);

    let kv_e2ee = NetworkKvDoc {
        key: "secrets/k".into(),
        net_id: net_id.clone(),
        value: None,
        ciphertext_v1: Some(ct.clone()),
        tags: vec![],
        byte_len: 128,
        version: 2,
        updated_by: evm_caip.clone(),
        updated_at: ts.clone(),
        expires_at: ts.clone(),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_kv/k2", &kv_e2ee).unwrap();
    let rt_kv_e2ee: NetworkKvDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_kv_e2ee.ciphertext_v1, Some(ct));

    let inv = InviteDoc {
        token_hash: "c".repeat(64),
        net_id: net_id.clone(),
        network_name: "Serde Net".into(),
        created_by: sol_caip.clone(),
        role: NetworkRole::Member,
        target_wallet: Some(evm_caip.clone()),
        min_tier: MinAdmissionTier::SessionVerified,
        min_eigentrust: None,
        max_uses: 1,
        uses: 0,
        revoked: false,
        created_membership_rev: 0,
        created_at: ts.clone(),
        expires_at: ts.clone(),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_invites/i1", &inv).unwrap();
    let rt_inv: InviteDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_inv.token_hash, inv.token_hash);

    let mut wrapped_keys = BTreeMap::new();
    wrapped_keys.insert(
        sol_caip.clone(),
        WrappedEpochKey {
            ephemeral_pk_hex: "11".repeat(32),
            iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
            ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
        },
    );
    wrapped_keys.insert(
        evm_caip.clone(),
        WrappedEpochKey {
            ephemeral_pk_hex: "22".repeat(32),
            iv_b64: base64::engine::general_purpose::STANDARD.encode([3u8; 12]),
            ct_b64: base64::engine::general_purpose::STANDARD.encode([4u8; 48]),
        },
    );
    let epoch = EpochBundleDoc {
        net_id: net_id.clone(),
        epoch: 1,
        admin_wallet: sol_caip.clone(),
        wrapped_keys,
        manifest_sig: "msig".into(),
        created_at: now,
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_epochs/0000000001", &epoch).unwrap();
    let rt_ep: EpochBundleDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_ep.wrapped_keys.len(), 2);

    let kb = KeyBindingDoc {
        wallet: sol_caip.clone(),
        enc_pk_hex: "33".repeat(32),
        key_version: 1,
        issued_at: now.to_rfc3339(),
        expires_at_iso: now.to_rfc3339(),
        wallet_sig: "wsig".into(),
        expires_at: Some(ts.clone()),
    };
    let d = FirestoreDb::serialize_to_doc("pnet_key_bindings/kb1", &kb).unwrap();
    let rt_kb: KeyBindingDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_kb.enc_pk_hex, kb.enc_pk_hex);

    let quota = NetworkQuotaDoc {
        writes: 5,
        doc_reads: 100,
        starter_nets_created: 1,
        expires_at: ts,
    };
    let d = FirestoreDb::serialize_to_doc("pnet_quotas/q1", &quota).unwrap();
    let rt_q: NetworkQuotaDoc = FirestoreDb::deserialize_doc_to(&d).unwrap();
    assert_eq!(rt_q.starter_nets_created, 1);
}

// ===========================================================================
// Audit #6 Hardening Regression Tests (PN-AUD-2..14 & PN-OBS-1..6)
// ===========================================================================

#[tokio::test]
async fn pn_aud_2_linked_live_room_single_active_owner_wallet_revocation_and_close() {
    let (nets, inbox, comms, hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(61);
    let (_sk_b, pub_b, caip_b) = test_sol_keypair(62);
    let (_sk_c, pub_c, caip_c) = test_sol_keypair(63);
    let (_sk_d, pub_d, caip_d) = test_sol_keypair(64);

    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    // Owner A creates network and invites B (Admin) and C (Member).
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Linked Room Audit".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Admin),
                    target_wallet: Some(pub_b.clone()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![pub_c.clone()],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id.clone();
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: created.invite.unwrap().invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    nets.join_with_invite(
        &pub_c,
        JoinNetworkRequest {
            invite_token: created.pending_invites[0].invite_token.clone(),
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();

    // Admin B opens the linked live room -> owner_wallet MUST be Owner A (NOT Admin B!).
    let room1 = nets
        .open_live_room(
            &pub_b,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(room1.owner_wallet, caip_a);
    assert_eq!(room1.members.len(), 3);

    // Calling open_live_room a second time returns the SAME active room (no duplicate rooms!).
    let room1_again = nets
        .open_live_room(
            &pub_a,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(room1_again.room_id, room1.room_id);

    // Direct join_room and add_room_member on a linked room MUST be rejected with Forbidden (403).
    assert!(matches!(
        comms.join_room(&caip_d, &room1.room_id).await,
        Err(crate::comms::CommsError::Forbidden(_))
    ));
    assert!(matches!(
        comms
            .add_room_member(
                &caip_a,
                &room1.room_id,
                swarm_comms::RoomMember {
                    wallet: caip_d.clone(),
                    seat_alias: None,
                    role: swarm_comms::MemberRole::Worker,
                    team_id: None,
                    muted: false,
                },
            )
            .await,
        Err(crate::comms::CommsError::Forbidden(_))
    ));

    // Subscribe A, B, C on RealtimeHub for the linked room.
    let (_tx_a, mut rx_a) = hub.connect(&caip_a, std::iter::empty());
    let (_tx_b, mut rx_b) = hub.connect(&caip_b, std::iter::empty());
    let (_tx_c, mut rx_c) = hub.connect(&caip_c, std::iter::empty());
    hub.subscribe(&caip_a, &room1.room_id);
    hub.subscribe(&caip_b, &room1.room_id);
    hub.subscribe(&caip_c, &room1.room_id);

    // Owner A kicks Admin B -> B is transactionally removed from room members/member_wallets/joined_wallets & hub.
    nets.remove_member(&pub_a, &net_id, &pub_b).await.unwrap();
    assert!(matches!(
        comms.get_room_for_member(&caip_b, &room1.room_id).await,
        Err(crate::comms::CommsError::Forbidden(_))
    ));
    assert!(matches!(
        comms
            .send_room_text(
                &caip_b,
                SendRoomTextRequest {
                    room_id: room1.room_id.clone(),
                    text: "kicked admin trying to post".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await,
        Err(crate::comms::CommsError::Forbidden(_))
    ));
    // Owner A sends message in linked room -> C receives it, kicked B receives ZERO frames.
    comms
        .send_room_text(
            &caip_a,
            SendRoomTextRequest {
                room_id: room1.room_id.clone(),
                text: "secret post-kick room note".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .unwrap();
    assert!(rx_c.try_recv().is_ok());
    assert!(rx_b.try_recv().is_err());

    // Invite D and call open_live_room -> syncs {A, C, D} into the SAME room without re-adding kicked B!
    let inv_d = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: Some(pub_d.clone()),
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    nets.join_with_invite(
        &pub_d,
        JoinNetworkRequest {
            invite_token: inv_d.invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    let synced = nets
        .open_live_room(
            &pub_a,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(synced.room_id, room1.room_id);
    assert!(synced.member_wallets.contains(&caip_d));
    assert!(!synced.member_wallets.contains(&caip_b));

    // Close the network -> linked live room is marked closed and all members unsubscribed from hub.
    while rx_a.try_recv().is_ok() {}
    while rx_c.try_recv().is_ok() {}
    nets.close_network(&pub_a, &net_id).await.unwrap();
    assert!(hub.connected_room_members(&room1.room_id).is_empty());
    assert!(matches!(
        comms
            .send_room_text(
                &caip_a,
                SendRoomTextRequest {
                    room_id: room1.room_id.clone(),
                    text: "after close".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await,
        Err(crate::comms::CommsError::BadRequest(_))
    ));
}

#[tokio::test]
async fn pn_aud_3_transactional_mutations_empty_update_member_and_membership_rev_race() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(65);
    let (_sk_b, pub_b, _caip_b) = test_sol_keypair(66);
    let (_sk_c, pub_c, caip_c) = test_sol_keypair(67);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Tx Audit".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::ReadOnly),
                    target_wallet: Some(pub_b.clone()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![pub_c.clone()],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id.clone();
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: created.invite.unwrap().invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    nets.join_with_invite(
        &pub_c,
        JoinNetworkRequest {
            invite_token: created.pending_invites[0].invite_token.clone(),
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();

    // Empty UpdateMemberRequest from ReadOnly B targeting Owner A MUST fail with ForbiddenRole (403).
    assert!(matches!(
        nets.update_member(
            &pub_b,
            &net_id,
            &pub_a,
            UpdateMemberRequest {
                role: None,
                alias: None,
                capabilities: None,
                notify_webhook: None,
            },
            None,
        )
        .await,
        Err(NetworkError::ForbiddenRole(_))
    ));
    // Empty UpdateMemberRequest from Owner A targeting Member C MUST fail with BadRequest (400).
    assert!(matches!(
        nets.update_member(
            &pub_a,
            &net_id,
            &pub_c,
            UpdateMemberRequest {
                role: None,
                alias: None,
                capabilities: None,
                notify_webhook: None,
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));

    // Verify membership_rev bumps on remove_member_atomic and stale expected_membership_rev
    // is rejected with 409 `membership_changed` in publish_epoch_atomic.
    let net_before = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(net_before.membership_rev, 0);
    nets.remove_member(&pub_a, &net_id, &pub_b).await.unwrap();
    let net_after = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(net_after.membership_rev, 1);

    let sample_wrap = WrappedEpochKey {
        ephemeral_pk_hex: "11".repeat(32),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
    };
    let mut wraps = BTreeMap::new();
    wraps.insert(caip_a.clone(), sample_wrap.clone());
    wraps.insert(caip_c.clone(), sample_wrap);
    let m1 = epoch_manifest_message(&net_id, 1, &caip_a, &wraps);
    let stale_bundle = EpochBundleDoc {
        net_id: net_id.clone(),
        epoch: 1,
        admin_wallet: caip_a.clone(),
        wrapped_keys: wraps,
        manifest_sig: sign_sol(&sk_a, &m1),
        created_at: chrono::Utc::now(),
        expires_at: net_after.expires_at.clone(),
    };
    // Passing stale expected_membership_rev = 0 while live membership_rev = 1 MUST fail with 409!
    let err = nets
        .store_for_test()
        .publish_epoch_atomic(&stale_bundle, 0, chrono::Utc::now())
        .await
        .unwrap_err();
    assert_eq!(err.code(), "membership_changed");
    assert_eq!(err.status_code(), StatusCode::CONFLICT);
    // rotation_required MUST remain true!
    let still_rot = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert!(still_rot.rotation_required);

    // Passing current expected_membership_rev = 1 succeeds!
    let ok_net = nets
        .store_for_test()
        .publish_epoch_atomic(&stale_bundle, 1, chrono::Utc::now())
        .await
        .unwrap();
    assert!(!ok_net.rotation_required);
    assert_eq!(ok_net.key_epoch, 1);

    // Once closed, transactional mutations fail closed with 404.
    nets.close_network(&pub_a, &net_id).await.unwrap();
    assert!(matches!(
        nets.update_network(
            &pub_a,
            &net_id,
            UpdateNetworkRequest {
                name: Some("After Close".into()),
                description: None,
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
}

#[tokio::test]
async fn pn_aud_4_aad_version_2_binds_kv_version_and_reply_to() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(68);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "AAD v2 Swarm".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;

    let mut wraps = BTreeMap::new();
    wraps.insert(
        caip_a.clone(),
        WrappedEpochKey {
            ephemeral_pk_hex: "11".repeat(32),
            iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
            ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
        },
    );
    let m1 = epoch_manifest_message(&net_id, 1, &caip_a, &wraps);
    nets.publish_epoch(
        &pub_a,
        &net_id,
        PublishEpochRequest {
            epoch: 1,
            wrapped_keys: wraps,
            manifest_sig: sign_sol(&sk_a, &m1),
        },
        None,
    )
    .await
    .unwrap();

    // Reject aad_version 0 and 3.
    let mut bad_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([3u8; 48]),
        aad_version: 3,
        sender_sig: "placeholder".into(),
        blind_tags: vec![],
    };
    assert!(bad_env.validate().is_err());
    bad_env.aad_version = 0;
    assert!(bad_env.validate().is_err());

    // KV aad_version = 2 requires expected_version and binds domain `"swarm:pnet:msg:v2"`.
    let mut kv_v1_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([11u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([12u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([13u8; 48]),
        aad_version: 2,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let kv_aad_v1 =
        canonical_ciphertext_aad_v(2, &net_id, "kv:state/k", 1, &caip_a, "kv", "state/k@v1")
            .unwrap();
    kv_v1_env.sender_sig = sign_sol(
        &sk_a,
        &ciphertext_sender_sig_message(&kv_aad_v1, &kv_v1_env),
    );

    // Missing expected_version fails closed.
    assert!(matches!(
        nets.put_kv(
            &pub_a,
            &net_id,
            "state/k",
            PutKvRequest {
                value: None,
                ciphertext_v1: Some(kv_v1_env.clone()),
                tags: vec![],
                expected_version: None,
                ttl_secs: None,
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));

    // Correct expected_version = 0 -> target_version = 1 succeeds!
    let saved_v1 = nets
        .put_kv(
            &pub_a,
            &net_id,
            "state/k",
            PutKvRequest {
                value: None,
                ciphertext_v1: Some(kv_v1_env.clone()),
                tags: vec![],
                expected_version: Some(0),
                ttl_secs: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(saved_v1.version, 1);

    // Replaying v1 envelope at expected_version = 1 (target v2) MUST fail signature verification!
    assert!(matches!(
        nets.put_kv(
            &pub_a,
            &net_id,
            "state/k",
            PutKvRequest {
                value: None,
                ciphertext_v1: Some(kv_v1_env),
                tags: vec![],
                expected_version: Some(1),
                ttl_secs: None,
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));

    // Entry aad_version = 2 binds reply_to into item_id = "reply:{reply_to}" under v2 domain
    // and intentionally omits delivery_key so any peer reading via read_entries() can decrypt.
    let mut reply_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([21u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([22u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([23u8; 48]),
        aad_version: 2,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let reply_aad = canonical_ciphertext_aad_v(
        2,
        &net_id,
        "channel:general",
        1,
        &caip_a,
        "entry",
        "reply:00000000000000000001_abcd1234",
    )
    .unwrap();
    reply_env.sender_sig = sign_sol(
        &sk_a,
        &ciphertext_sender_sig_message(&reply_aad, &reply_env),
    );

    // Tampering reply_to (or stripping it) MUST fail verification!
    assert!(matches!(
        nets.publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(reply_env.clone()),
                tags: vec![],
                reply_to: Some("00000000000000000002_deadbeef".into()),
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("dk-r1".into()),
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));
    // Matching reply_to succeeds even with untrimmed delivery_key!
    let posted = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(reply_env),
                tags: vec![],
                reply_to: Some("00000000000000000001_abcd1234".into()),
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("  dk-r1  ".into()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        posted.reply_to.as_deref(),
        Some("00000000000000000001_abcd1234")
    );

    // Empty reply_to with aad_version = 2 binds "reply:" cleanly (PN-3).
    let mut empty_reply_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([31u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([32u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([33u8; 48]),
        aad_version: 2,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let empty_reply_aad =
        canonical_ciphertext_aad_v(2, &net_id, "channel:general", 1, &caip_a, "entry", "reply:")
            .unwrap();
    empty_reply_env.sender_sig = sign_sol(
        &sk_a,
        &ciphertext_sender_sig_message(&empty_reply_aad, &empty_reply_env),
    );
    let posted_empty = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(empty_reply_env),
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: Some("dk-r2".into()),
            },
            None,
        )
        .await
        .unwrap();
    assert!(posted_empty.reply_to.is_none());

    // Downgrading AAD domain (signing v1 domain while claiming aad_version=2) MUST fail!
    let mut downgrade_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([41u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([42u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([43u8; 48]),
        aad_version: 2,
        sender_sig: String::new(),
        blind_tags: vec![],
    };
    let v1_domain_aad =
        canonical_ciphertext_aad(&net_id, "channel:general", 1, &caip_a, "entry", "reply:");
    downgrade_env.sender_sig = sign_sol(
        &sk_a,
        &ciphertext_sender_sig_message(&v1_domain_aad, &downgrade_env),
    );
    assert!(matches!(
        nets.publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: None,
                ciphertext_v1: Some(downgrade_env),
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));
}

#[tokio::test]
async fn pn_aud_5_key_binding_strict_rfc3339_ttl_clamp_and_same_version_protection() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(69);
    let now = chrono::Utc::now();
    let pk1 = "11".repeat(32);
    let pk2 = "22".repeat(32);

    let make_req = |pk: &str, ver: u32, issued: String, expires: String| {
        let msg = key_binding_message(&caip_a, pk, ver, &issued, &expires);
        PutKeyBindingRequest {
            enc_pk_hex: pk.to_string(),
            key_version: ver,
            issued_at: issued,
            expires_at_iso: expires,
            wallet_sig: sign_sol(&sk_a, &msg),
        }
    };

    // Newline smuggling rejected.
    assert!(nets
        .put_key_binding(
            &pub_a,
            make_req(
                &pk1,
                1,
                format!("{}\n", now.to_rfc3339()),
                (now + chrono::Duration::days(30)).to_rfc3339(),
            ),
            None,
        )
        .await
        .is_err());

    // issued_at > now + 5m rejected.
    assert!(nets
        .put_key_binding(
            &pub_a,
            make_req(
                &pk1,
                1,
                (now + chrono::Duration::minutes(10)).to_rfc3339(),
                (now + chrono::Duration::days(30)).to_rfc3339(),
            ),
            None,
        )
        .await
        .is_err());

    // Expired expires_at_iso <= now rejected.
    assert!(nets
        .put_key_binding(
            &pub_a,
            make_req(
                &pk1,
                1,
                (now - chrono::Duration::days(10)).to_rfc3339(),
                (now - chrono::Duration::minutes(1)).to_rfc3339(),
            ),
            None,
        )
        .await
        .is_err());

    // Lifetime > 366 days rejected.
    assert!(nets
        .put_key_binding(
            &pub_a,
            make_req(
                &pk1,
                1,
                now.to_rfc3339(),
                (now + chrono::Duration::days(367)).to_rfc3339(),
            ),
            None,
        )
        .await
        .is_err());

    // Valid short-lived binding (10 days): Firestore TTL clamped to expires_at_iso (<= 10d, not 365d).
    let issued_1 = now.to_rfc3339();
    let exp_10d = now + chrono::Duration::days(10);
    let req1 = make_req(&pk1, 1, issued_1.clone(), exp_10d.to_rfc3339());
    let saved1 = nets
        .put_key_binding(&pub_a, req1.clone(), None)
        .await
        .unwrap();
    assert!(saved1.expires_at.as_ref().unwrap().0 <= exp_10d + chrono::Duration::seconds(1));

    // Exact idempotent replay at same key_version succeeds.
    let replay = nets.put_key_binding(&pub_a, req1, None).await.unwrap();
    assert_eq!(replay.enc_pk_hex, pk1);

    // Overwriting same key_version with a DIFFERENT enc_pk_hex fails with 409 key_version_conflict!
    let conflict_err = nets
        .put_key_binding(
            &pub_a,
            make_req(&pk2, 1, issued_1, exp_10d.to_rfc3339()),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(conflict_err.code(), "key_version_conflict");
    assert_eq!(conflict_err.status_code(), StatusCode::CONFLICT);

    // 366-day binding at key_version=2 succeeds and clamps Firestore TTL to <= now + 365d.
    let exp_366d = now + chrono::Duration::days(366);
    let saved2 = nets
        .put_key_binding(
            &pub_a,
            make_req(&pk2, 2, now.to_rfc3339(), exp_366d.to_rfc3339()),
            None,
        )
        .await
        .unwrap();
    assert!(
        saved2.expires_at.as_ref().unwrap().0
            <= now + chrono::Duration::days(365) + chrono::Duration::seconds(5)
    );
}

#[test]
fn pn_aud_6_verify_evm_eip191_rejects_malleable_high_s_and_out_of_range_scalars() {
    // secp256k1 order N and N/2.
    let n: [u8; 32] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFE, 0xBA, 0xAE, 0xDC, 0xE6, 0xAF, 0x48, 0xA0, 0x3B, 0xBF, 0xD2, 0x5E, 0x8C, 0xD0, 0x36,
        0x41, 0x41,
    ];
    let sub_be_256 = |a: &[u8; 32], b: &[u8; 32]| -> [u8; 32] {
        let mut out = [0u8; 32];
        let mut borrow: u16 = 0;
        let mut i = 32usize;
        while i > 0 {
            i = i.saturating_sub(1);
            let av = u16::from(a[i]);
            let bv = u16::from(b[i]).saturating_add(borrow);
            if av < bv {
                out[i] = (av.saturating_add(256)).saturating_sub(bv) as u8;
                borrow = 1;
            } else {
                out[i] = av.saturating_sub(bv) as u8;
                borrow = 0;
            }
        }
        out
    };

    let msg = "swarm:pnet:keybind:v1\ntest-low-s";
    let digest = chain_core::onchain_action::eip191_digest(msg.as_bytes());
    // secp256k1 generator G.x (guaranteed valid curve x-coordinate, 0 < r < N).
    let r: [u8; 32] = [
        0x79, 0xBE, 0x66, 0x7E, 0xF9, 0xDC, 0xBB, 0xAC, 0x55, 0xA0, 0x62, 0x95, 0xCE, 0x87, 0x0B,
        0x07, 0x02, 0x9B, 0xFC, 0xDB, 0x2D, 0xCE, 0x28, 0xD9, 0x59, 0xF2, 0x81, 0x5B, 0x16, 0xF8,
        0x17, 0x98,
    ];
    let low_s = [0x22u8; 32];
    let mut rs_low = [0u8; 64];
    rs_low[..32].copy_from_slice(&r);
    rs_low[32..].copy_from_slice(&low_s);

    // Recover canonical signer address for (digest, r, low_s, v=0).
    let recovered_low =
        solana_sdk::secp256k1_recover::secp256k1_recover(&digest, 0, &rs_low).unwrap();
    let pub_hash = chain_core::cert_schema::keccak256(&recovered_low.to_bytes());
    let caip_evm = format!("eip155:8453:0x{}", hex::encode(&pub_hash[12..32]));

    // Low-S signature (v = 27) MUST verify.
    let low_sig_hex = format!("0x{}1b", hex::encode(rs_low));
    assert!(verify_caip10_signature(&caip_evm, msg, &low_sig_hex).is_ok());

    // Construct malleable twin (r, N - s, v ^ 1 -> 28): secp256k1_recover STILL recovers
    // the exact same public key, proving only our canonical low-S check blocks it!
    let high_s = sub_be_256(&n, &low_s);
    let mut rs_high = [0u8; 64];
    rs_high[..32].copy_from_slice(&r);
    rs_high[32..].copy_from_slice(&high_s);
    let recovered_high =
        solana_sdk::secp256k1_recover::secp256k1_recover(&digest, 1, &rs_high).unwrap();
    assert_eq!(recovered_low.to_bytes(), recovered_high.to_bytes());

    let high_sig_hex = format!("0x{}1c", hex::encode(rs_high));
    assert!(verify_caip10_signature(&caip_evm, msg, &high_sig_hex).is_err());

    // Zero r, r == N, zero s, and HALF_N + 1 MUST all fail.
    let zero_r = format!("0x{}{}1b", hex::encode([0u8; 32]), hex::encode(low_s));
    assert!(verify_caip10_signature(&caip_evm, msg, &zero_r).is_err());
    let n_r = format!("0x{}{}1b", hex::encode(n), hex::encode(low_s));
    assert!(verify_caip10_signature(&caip_evm, msg, &n_r).is_err());
    let zero_s = format!("0x{}{}1b", hex::encode(r), hex::encode([0u8; 32]));
    assert!(verify_caip10_signature(&caip_evm, msg, &zero_s).is_err());
    let half_n_plus_1: [u8; 32] = [
        0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0x5D, 0x57, 0x6E, 0x73, 0x57, 0xA4, 0x50, 0x1D, 0xDF, 0xE9, 0x2F, 0x46, 0x68, 0x1B,
        0x20, 0xA1,
    ];
    let boundary_high = format!("0x{}{}1b", hex::encode(r), hex::encode(half_n_plus_1));
    assert!(verify_caip10_signature(&caip_evm, msg, &boundary_high).is_err());
}

#[tokio::test]
async fn pn_aud_7_rbac_invite_hierarchy_and_revoke_kicked_members_invites() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(71);
    let (_sk_b, pub_b, _caip_b) = test_sol_keypair(72);
    let (_sk_c, pub_c, _caip_c) = test_sol_keypair(73);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    // Owner creates network + Admin invite for B.
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "RBAC Invites".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Admin),
                    target_wallet: Some(pub_b.clone()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: created.invite.unwrap().invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();

    // Admin B CANNOT mint an Admin invite (403 ForbiddenRole).
    assert!(matches!(
        nets.create_invite(
            &pub_b,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Admin),
                target_wallet: None,
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await,
        Err(NetworkError::ForbiddenRole(_))
    ));

    // Admin B CAN mint a Member backdoor invite; Owner A also mints a targeted invite for B.
    let backdoor_inv = nets
        .create_invite(
            &pub_b,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(5),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let targeted_b_inv = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: Some(pub_b.clone()),
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();

    // Owner A kicks B -> BOTH B's backdoor invite AND targeted invite for B MUST be deleted!
    nets.remove_member(&pub_a, &net_id, &pub_b).await.unwrap();
    assert!(nets
        .store_for_test()
        .get_invite(&backdoor_inv.invite.token_hash)
        .await
        .unwrap()
        .is_none());
    assert!(nets
        .store_for_test()
        .get_invite(&targeted_b_inv.invite.token_hash)
        .await
        .unwrap()
        .is_none());

    // Neither C nor B can redeem those deleted invites!
    assert!(matches!(
        nets.join_with_invite(
            &pub_c,
            JoinNetworkRequest {
                invite_token: backdoor_inv.invite_token,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
    assert!(matches!(
        nets.join_with_invite(
            &pub_b,
            JoinNetworkRequest {
                invite_token: targeted_b_inv.invite_token,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
}

#[tokio::test]
async fn pn_aud_8_target_wallets_cap_metered_write_paths_and_key_binding_reads() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(74);
    let (_sk_b, pub_b, _caip_b) = test_sol_keypair(75);
    let now = chrono::Utc::now();

    // Starter SessionVerified network has max_members = 8, daily_writes_per_wallet = 50.
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Quota Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: Some(pub_b.clone()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let inv_hash = created.invite.as_ref().unwrap().invite.token_hash.clone();

    // Target wallets exceeding net.max_members (8) MUST be rejected BEFORE Firestore reads.
    let too_many_targets: Vec<String> = (100u8..112u8).map(|s| test_sol_keypair(s).1).collect();
    assert!(matches!(
        nets.publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: Some("fanout dos".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: Some(too_many_targets),
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));

    // Verify update_member, put_key_binding, revoke_invite all bump wallet daily writes.
    let day = now.format("%Y%m%d").to_string();
    let w_bucket = format!("w:{caip_a}:{day}");
    let writes_after_create = nets
        .store_for_test()
        .get_quota(&w_bucket)
        .await
        .unwrap()
        .unwrap()
        .writes;
    assert_eq!(writes_after_create, 1);

    nets.update_member(
        &pub_a,
        &net_id,
        &pub_a,
        UpdateMemberRequest {
            role: None,
            alias: Some(Some("boss".into())),
            capabilities: None,
            notify_webhook: None,
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        nets.store_for_test()
            .get_quota(&w_bucket)
            .await
            .unwrap()
            .unwrap()
            .writes,
        2
    );

    let kb_msg = key_binding_message(
        &caip_a,
        &"11".repeat(32),
        1,
        &now.to_rfc3339(),
        &(now + chrono::Duration::days(30)).to_rfc3339(),
    );
    nets.put_key_binding(
        &pub_a,
        PutKeyBindingRequest {
            enc_pk_hex: "11".repeat(32),
            key_version: 1,
            issued_at: now.to_rfc3339(),
            expires_at_iso: (now + chrono::Duration::days(30)).to_rfc3339(),
            wallet_sig: sign_sol(&sk_a, &kb_msg),
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        nets.store_for_test()
            .get_quota(&w_bucket)
            .await
            .unwrap()
            .unwrap()
            .writes,
        3
    );

    nets.revoke_invite(&pub_a, &net_id, &inv_hash, None)
        .await
        .unwrap();
    assert_eq!(
        nets.store_for_test()
            .get_quota(&w_bucket)
            .await
            .unwrap()
            .unwrap()
            .writes,
        4
    );

    // Exhaust SessionVerified wallet write quota (50) and verify put_key_binding rejects with 429!
    nets.store_for_test()
        .bump_quota(&w_bucket, 46, 0, 0, now)
        .await
        .unwrap();
    let kb_msg2 = key_binding_message(
        &caip_a,
        &"22".repeat(32),
        2,
        &now.to_rfc3339(),
        &(now + chrono::Duration::days(30)).to_rfc3339(),
    );
    let err = nets
        .put_key_binding(
            &pub_a,
            PutKeyBindingRequest {
                enc_pk_hex: "22".repeat(32),
                key_version: 2,
                issued_at: now.to_rfc3339(),
                expires_at_iso: (now + chrono::Duration::days(30)).to_rfc3339(),
                wallet_sig: sign_sol(&sk_a, &kb_msg2),
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "daily_write_quota_exceeded");

    // Exhaust SessionVerified read quota (1000) via get_key_binding metering!
    nets.store_for_test()
        .bump_quota(&w_bucket, 0, 1_000, 0, now)
        .await
        .unwrap();
    // Flush batch threshold is 50 reads; 50 calls to get_key_binding trigger flush and trip quota.
    let mut hit_read_quota = false;
    for _ in 0..55 {
        match nets.get_key_binding(&pub_a, &pub_a).await {
            Ok(_) => {}
            Err(e) if e.code() == "daily_read_quota_exceeded" => {
                hit_read_quota = true;
                break;
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert!(
        hit_read_quota,
        "get_key_binding MUST enforce metered read quota"
    );
}

#[tokio::test]
async fn pn_aud_9_strict_sequential_epoch_and_wrapped_key_validation() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (sk_a, pub_a, caip_a) = test_sol_keypair(76);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Strict Epoch".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;

    let good_wrap = WrappedEpochKey {
        ephemeral_pk_hex: "11".repeat(32),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
    };

    // Jumping directly to u32::MAX (or epoch 2 when current is 0) MUST fail with 409 invalid_epoch_jump!
    for bad_epoch in [2u32, u32::MAX] {
        let mut wraps = BTreeMap::new();
        wraps.insert(caip_a.clone(), good_wrap.clone());
        let msg = epoch_manifest_message(&net_id, bad_epoch, &caip_a, &wraps);
        let err = nets
            .publish_epoch(
                &pub_a,
                &net_id,
                PublishEpochRequest {
                    epoch: bad_epoch,
                    wrapped_keys: wraps,
                    manifest_sig: sign_sol(&sk_a, &msg),
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_epoch_jump");
        assert_eq!(err.status_code(), StatusCode::CONFLICT);
    }

    // Malformed WrappedEpochKey entries MUST be rejected.
    let bad_wraps = [
        // Uppercase hex
        WrappedEpochKey {
            ephemeral_pk_hex: "AA".repeat(32),
            ..good_wrap.clone()
        },
        // Delimiter injection `:`
        WrappedEpochKey {
            iv_b64: format!("{}:extra", good_wrap.iv_b64),
            ..good_wrap.clone()
        },
        // Whitespace/newline smuggling
        WrappedEpochKey {
            ct_b64: format!("{}\n", good_wrap.ct_b64),
            ..good_wrap.clone()
        },
        // Wrong IV byte length (16 instead of 12)
        WrappedEpochKey {
            iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 16]),
            ..good_wrap.clone()
        },
        // Wrong CT byte length (32 instead of 48)
        WrappedEpochKey {
            ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 32]),
            ..good_wrap.clone()
        },
    ];
    for bw in bad_wraps {
        let mut wraps = BTreeMap::new();
        wraps.insert(caip_a.clone(), bw);
        let msg = epoch_manifest_message(&net_id, 1, &caip_a, &wraps);
        assert!(matches!(
            nets.publish_epoch(
                &pub_a,
                &net_id,
                PublishEpochRequest {
                    epoch: 1,
                    wrapped_keys: wraps,
                    manifest_sig: sign_sol(&sk_a, &msg),
                },
                None,
            )
            .await,
            Err(NetworkError::BadRequest(_))
        ));
    }

    // Valid sequential epoch 1 succeeds, re-publishing epoch 1 fails with stale_epoch.
    let mut wraps = BTreeMap::new();
    wraps.insert(caip_a.clone(), good_wrap);
    let msg = epoch_manifest_message(&net_id, 1, &caip_a, &wraps);
    nets.publish_epoch(
        &pub_a,
        &net_id,
        PublishEpochRequest {
            epoch: 1,
            wrapped_keys: wraps.clone(),
            manifest_sig: sign_sol(&sk_a, &msg),
        },
        None,
    )
    .await
    .unwrap();
    let replay_err = nets
        .publish_epoch(
            &pub_a,
            &net_id,
            PublishEpochRequest {
                epoch: 1,
                wrapped_keys: wraps,
                manifest_sig: sign_sol(&sk_a, &msg),
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(replay_err.code(), "stale_epoch");
}

#[tokio::test]
async fn pn_aud_11_12_13_14_sanitization_invite_cleanup_and_monotonic_channel_head() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(77);
    let (_sk_b, pub_b, _caip_b) = test_sol_keypair(78);
    let (_sk_c, pub_c, _caip_c) = test_sol_keypair(79);
    let evm_mixed_1 = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf02";
    let evm_mixed_2 = "0xabcdef0123456789abcdef0123456789abcdef02";

    // PN-AUD-13: Duplicate initial_invites collapse cleanly; exceeding max_active_invites_per_network
    // (5 for SessionVerified) with inline + unique initial_invites fails BEFORE persisting.
    let too_many_initial: Vec<String> = (120u8..126u8).map(|s| test_sol_keypair(s).1).collect();
    assert!(matches!(
        nets.create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Over Cap".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: too_many_initial,
                ttl_hours: Some(24),
            },
            None,
        )
        .await,
        Err(NetworkError::BadRequest(_))
    ));
    assert_eq!(nets.list_networks(&pub_a, false).await.unwrap().count, 0);

    // Deduplicate same EVM address in different casing + self wallet!
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Hygiene Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![
                    pub_a.clone(),
                    evm_mixed_1.into(),
                    evm_mixed_2.into(),
                    pub_b.clone(),
                    pub_b.clone(),
                ],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    assert_eq!(created.pending_invites.len(), 2);

    // PN-AUD-12: Path-traversal / non-hex / uppercase token_hash rejected by revoke_invite.
    assert!(matches!(
        nets.revoke_invite(&pub_a, &net_id, "../private_networks/pwn", None)
            .await,
        Err(NetworkError::BadRequest(_))
    ));
    assert!(matches!(
        nets.revoke_invite(&pub_a, &net_id, &"AA".repeat(32), None)
            .await,
        Err(NetworkError::BadRequest(_))
    ));
    assert!(nets.store_for_test().get_invite("../escape").await.is_err());

    // PN-AUD-13: revoke_invite deletes doc; single-use redeem deletes doc.
    let pending_hash = created.pending_invites[0].invite.token_hash.clone();
    nets.revoke_invite(&pub_a, &net_id, &pending_hash, None)
        .await
        .unwrap();
    assert!(nets
        .store_for_test()
        .get_invite(&pending_hash)
        .await
        .unwrap()
        .is_none());

    let inline_inv = created.invite.unwrap();
    nets.join_with_invite(
        &pub_c,
        JoinNetworkRequest {
            invite_token: inline_inv.invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    assert!(nets
        .store_for_test()
        .get_invite(&inline_inv.invite.token_hash)
        .await
        .unwrap()
        .is_none());

    // PN-AUD-11: Recursive JSON sanitization strips BiDi from nested values AND object keys.
    let kv = nets
        .put_kv(
            &pub_a,
            &net_id,
            "nested/obj",
            PutKvRequest {
                value: Some(serde_json::json!({
                    "k\u{202E}ey": ["val\u{202E}1", { "inner\u{200F}": "txt\u{202D}2" }]
                })),
                ciphertext_v1: None,
                tags: vec![],
                expected_version: Some(0),
                ttl_secs: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        kv.value.unwrap(),
        serde_json::json!({ "key": ["val1", { "inner": "txt2" }] })
    );

    // PN-AUD-11: reply_to rejects BiDi, control chars, slashes, uppercase.
    for bad_reply in [
        "0001_abcd\u{202E}",
        "0001_ABCD",
        "../escape",
        "bad\nreply",
        "bad reply",
    ] {
        assert!(matches!(
            nets.publish_entry(
                &pub_a,
                &net_id,
                "general",
                PublishEntryRequest {
                    kind: None,
                    body: Some("hello".into()),
                    ciphertext_v1: None,
                    tags: vec![],
                    reply_to: Some(bad_reply.into()),
                    target_wallets: None,
                    ttl_secs: None,
                    delivery_key: None,
                },
                None,
            )
            .await,
            Err(NetworkError::BadRequest(_))
        ));
    }

    // PN-AUD-14: Monotonic latest_entry_id under out-of-order entry insertion.
    let now = chrono::Utc::now();
    let exp = firestore::FirestoreTimestamp(now + chrono::Duration::hours(1));
    let newer = NetworkEntryDoc {
        entry_id: "00000000000000000020_bbbbbbbb".into(),
        net_id: net_id.clone(),
        channel: "general".into(),
        author_wallet: caip_a.clone(),
        author_alias: None,
        kind: EntryKind::Note,
        body: Some("newer".into()),
        ciphertext_v1: None,
        tags: vec![],
        reply_to: None,
        target_wallets: None,
        delivery_key_hash: None,
        created_at: firestore::FirestoreTimestamp(now),
        expires_at: exp.clone(),
        untrusted_data: true,
    };
    let older = NetworkEntryDoc {
        entry_id: "00000000000000000010_aaaaaaaa".into(),
        ..newer.clone()
    };
    let ch1 = nets
        .store_for_test()
        .insert_entry_and_bump_channel(&newer, now)
        .await
        .unwrap();
    assert_eq!(
        ch1.latest_entry_id.as_deref(),
        Some(newer.entry_id.as_str())
    );
    assert_eq!(ch1.entry_count, 1);

    let ch2 = nets
        .store_for_test()
        .insert_entry_and_bump_channel(&older, now)
        .await
        .unwrap();
    // latest_entry_id MUST stay at newer (monotonic max), while entry_count increments to 2!
    assert_eq!(
        ch2.latest_entry_id.as_deref(),
        Some(newer.entry_id.as_str())
    );
    assert_eq!(ch2.entry_count, 2);
}

#[tokio::test]
async fn pn_obs_1_3_4_6_jwt_rotation_strict_hex_alg_ttl_clamp_auth_conflict_and_global_read_cap() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(81);
    let (_sk_b, pub_b, _) = test_sol_keypair(82);

    // PN-OBS-3: validate_hex_32 rejects uppercase hex; CiphertextV1Envelope rejects xchacha20-poly1305 & uppercase blind_tags.
    assert!(validate_hex_32(&"AA".repeat(32), "pk").is_err());
    assert!(validate_hex_32(&"aa".repeat(32), "pk").is_ok());
    let xchacha_env = CiphertextV1Envelope {
        alg: "xchacha20-poly1305".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 24]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([3u8; 48]),
        aad_version: 1,
        sender_sig: "sig".into(),
        blind_tags: vec![],
    };
    assert!(xchacha_env.validate().is_err());
    let upper_tag_env = CiphertextV1Envelope {
        alg: "aes-256-gcm-hkdf-sha256".into(),
        epoch: 1,
        salt_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 32]),
        iv_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 12]),
        ct_b64: base64::engine::general_purpose::STANDARD.encode([3u8; 48]),
        aad_version: 1,
        sender_sig: "sig".into(),
        blind_tags: vec!["A".repeat(32)],
    };
    assert!(upper_tag_env.validate().is_err());

    // PN-OBS-4: Clamp entry & KV expires_at to net.expires_at (1-hour network clamps 7-day default).
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Short TTL Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(1),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let net_exp = created.network.expires_at.unwrap();

    let entry = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: None,
                body: Some("clamped ttl entry".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: Some(7 * 86_400),
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(entry.expires_at <= net_exp);

    let kv = nets
        .put_kv(
            &pub_a,
            &net_id,
            "clamped/k",
            PutKvRequest {
                value: Some(serde_json::json!({"ok": true})),
                ciphertext_v1: None,
                tags: vec![],
                expected_version: Some(0),
                ttl_secs: Some(7 * 86_400),
            },
            None,
        )
        .await
        .unwrap();
    assert!(kv.expires_at <= net_exp);

    // PN-OBS-4: In-memory delete_kv_atomic on expired doc returns Ok(false) and preserves kv_count.
    let past = chrono::Utc::now() - chrono::Duration::seconds(10);
    nets.store_for_test()
        .put_kv_atomic(
            &net_id,
            "expired/k",
            Some(serde_json::json!(1)),
            None,
            vec![],
            1,
            Some(0),
            &caip_a,
            past,
            None,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
    let kv_count_before = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap()
        .kv_count;
    let deleted_expired = nets
        .delete_kv(&pub_a, &net_id, "expired/k", None, None)
        .await
        .unwrap();
    assert!(!deleted_expired);
    let kv_count_after = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap()
        .kv_count;
    assert_eq!(kv_count_before, kv_count_after);

    // PN-OBS-1 & PN-OBS-4 (HTTP): dual-key JWT rotation & conflicting Mcp-Session-Id vs X-Inbox-Session.
    let inbox_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let mcp_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let jwt_curr = "current-jwt-secret-32-bytes-minimum!".to_string();
    let jwt_prev = "previous-jwt-secret-32-bytes-minimum".to_string();
    inbox_sessions.bind("inbox-a", &pub_a).await.unwrap();
    inbox_sessions
        .mark_verified("inbox-a", &pub_a)
        .await
        .unwrap();
    mcp_sessions.bind("mcp-b", &pub_b).await.unwrap();
    mcp_sessions.mark_verified("mcp-b", &pub_b).await.unwrap();
    let jwt_from_prev =
        crate::jwt::mint_user_jwt(&VerifiedWallet::new_for_test(&pub_a), &jwt_prev).unwrap();

    let router = networks_router(Arc::new(NetworksHttpState {
        networks: Arc::clone(&nets),
        inbox_session_binding: inbox_sessions,
        mcp_session_binding: mcp_sessions,
        jwt_secret: Some(jwt_curr),
        jwt_secret_previous: Some(jwt_prev),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base = format!("http://{addr}");
    let http = reqwest::Client::new();

    // PN-OBS-1: Previous JWT secret is accepted during rotation.
    let res = http
        .get(format!("{base}/v1/networks"))
        .header(header::AUTHORIZATION, format!("Bearer {jwt_from_prev}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // PN-OBS-4: Conflicting X-Inbox-Session (A) + Mcp-Session-Id (B) -> 400 conflicting_auth_headers!
    let conflict_res = http
        .get(format!("{base}/v1/networks"))
        .header("x-inbox-session", "inbox-a")
        .header("mcp-session-id", "mcp-b")
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_res.status(), StatusCode::BAD_REQUEST);
    let body: serde_json::Value = conflict_res.json().await.unwrap();
    assert_eq!(body["error"], "conflicting_auth_headers");

    // PN-OBS-6: Pod-wide unflushed read counter catches 50 distinct $0-SOL wallets (1 read each)
    // and trips GLOBAL_DAILY_DOC_READS_CAP!
    let now = chrono::Utc::now();
    let global_bucket = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{}", now.format("%Y%m%d"));
    nets.store_for_test()
        .bump_quota(
            &global_bucket,
            0,
            limits::GLOBAL_DAILY_DOC_READS_CAP.saturating_sub(10),
            0,
            now,
        )
        .await
        .unwrap();
    let mut tripped = false;
    for seed in 150u8..210u8 {
        let (_sk, pk, _) = test_sol_keypair(seed);
        match nets.get_key_binding(&pk, &pub_a).await {
            Err(NetworkError::NotFound) => {}
            Err(e) if e.code() == "global_daily_breaker_open" => {
                tripped = true;
                break;
            }
            other => panic!("unexpected result for wallet {seed}: {other:?}"),
        }
    }
    assert!(
        tripped,
        "distinct $0-SOL wallets doing 1 read each MUST flush pod-wide global counter and trip GLOBAL_DAILY_DOC_READS_CAP"
    );
}

#[tokio::test]
async fn pn_1_2_3_4_hardening_invariants() {
    let (sk_a, pub_a, caip_a) = test_sol_keypair(91);
    let (_sk_b, pub_b, caip_b) = test_sol_keypair(92);
    // Promote owner to Reputable so max_members = 128 for the 70-member open_live_room test.
    let reputable_rep = reputation_indexer::AgentReputation {
        wallet: pub_a.clone(),
        eigentrust_score: 0.15,
        rank: 3,
        rank_normalized: 0.9,
        is_anchor: false,
        settlements_received: 5,
        settlements_paid: 1,
        bug_bounties_received: 0,
        counterparty_count: 4,
        computed_at: chrono::Utc::now(),
        newest_edge_settled_at: Some(chrono::Utc::now()),
    };
    let inbox = Arc::new(
        Inbox::new_for_test()
            .with_test_wallet_verified(&caip_a)
            .with_test_reputation(&pub_a, reputable_rep)
            .with_test_wallet_verified(&caip_b),
    );
    let hub = Arc::new(RealtimeHub::new());
    let comms = Arc::new(CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&hub),
        Arc::new(DisabledLatentBlobStorage),
    ));
    let nets = Arc::new(PrivateNetworkService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&comms),
        Arc::clone(&hub),
    ));

    // ---------------------------------------------------------------------
    // PN-3: Reject all Curve25519 low-order points, >= p encodings & high-bit variants.
    // ---------------------------------------------------------------------
    let now = chrono::Utc::now();
    let issued = now.to_rfc3339();
    let expires = (now + chrono::Duration::days(30)).to_rfc3339();
    let bad_x25519_keys = [
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0100000000000000000000000000000000000000000000000000000000000000",
        "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
        "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "0000000000000000000000000000000000000000000000000000000000000080",
        "0100000000000000000000000000000000000000000000000000000000000080",
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    ];
    for bad_pk in bad_x25519_keys {
        let msg = key_binding_message(&caip_a, bad_pk, 1, &issued, &expires);
        let res = nets
            .put_key_binding(
                &pub_a,
                PutKeyBindingRequest {
                    enc_pk_hex: bad_pk.to_string(),
                    key_version: 1,
                    issued_at: issued.clone(),
                    expires_at_iso: expires.clone(),
                    wallet_sig: sign_sol(&sk_a, &msg),
                },
                None,
            )
            .await;
        assert!(
            matches!(res, Err(NetworkError::BadRequest(_))),
            "low-order/non-canonical X25519 key {bad_pk} MUST be rejected"
        );
    }

    // ---------------------------------------------------------------------
    // PN-4: read_entries(after=None) returns newest entry_id as next_cursor
    //       (polling with after=next_cursor returns 0 duplicates!).
    // ---------------------------------------------------------------------
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Hardening Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Admin),
                    target_wallet: None,
                    max_uses: Some(100),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id.clone();
    let admin_inv_token = created.invite.as_ref().unwrap().invite_token.clone();

    let mut ids = Vec::new();
    for i in 0..5 {
        let posted = nets
            .publish_entry(
                &pub_a,
                &net_id,
                "general",
                PublishEntryRequest {
                    kind: None,
                    body: Some(format!("msg-{i}")),
                    ciphertext_v1: None,
                    tags: vec![],
                    reply_to: None,
                    target_wallets: None,
                    ttl_secs: None,
                    delivery_key: None,
                },
                None,
            )
            .await
            .unwrap();
        ids.push(posted.entry_id);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let newest_id = ids.iter().max().unwrap().clone();
    let initial_page = nets
        .read_entries(&pub_a, &net_id, "general", None, Some(20), None, None)
        .await
        .unwrap();
    assert_eq!(initial_page.entries.len(), 5);
    assert_eq!(
        initial_page.next_cursor.as_deref(),
        Some(newest_id.as_str()),
        "PN-4: read_entries(after=None) next_cursor MUST be the newest entry_id"
    );
    let follow_page = nets
        .read_entries(
            &pub_a,
            &net_id,
            "general",
            initial_page.next_cursor.as_deref(),
            Some(20),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        follow_page.entries.len(),
        0,
        "PN-4: polling with after=<next_cursor> MUST return 0 duplicates"
    );

    // ---------------------------------------------------------------------
    // PN-1 & PN-4: notify_webhook_count tracking + delete_kv WS event.
    // ---------------------------------------------------------------------
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: admin_inv_token.clone(),
            alias: Some("admin-b".into()),
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    nets.update_member(
        &pub_b,
        &net_id,
        &caip_b,
        UpdateMemberRequest {
            role: None,
            alias: None,
            capabilities: None,
            notify_webhook: Some(true),
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        nets.store_for_test()
            .get_network(&net_id)
            .await
            .unwrap()
            .unwrap()
            .notify_webhook_count,
        1
    );

    // Subscribe owner on WS hub, put + delete KV, assert kv_deleted frame emitted!
    let (_tx_ws, mut rx_ws) = hub.connect(caip_a.clone(), vec![format!("pnet:{net_id}")]);
    nets.put_kv(
        &pub_a,
        &net_id,
        "state/ephemeral",
        PutKvRequest {
            value: Some(serde_json::json!({"v": 1})),
            ciphertext_v1: None,
            tags: vec![],
            expected_version: Some(0),
            ttl_secs: None,
        },
        None,
    )
    .await
    .unwrap();
    // Drain kv_updated frame
    let _ = rx_ws.try_recv();
    let deleted = nets
        .delete_kv(&pub_a, &net_id, "state/ephemeral", Some(1), None)
        .await
        .unwrap();
    assert!(deleted);
    let ws_frame = rx_ws
        .try_recv()
        .expect("PN-4: delete_kv MUST emit kv_deleted WS frame");
    match ws_frame {
        HubFrame::NetworkEvent(ev) => {
            assert_eq!(ev.event_kind, "kv_deleted");
            assert_eq!(ev.key.as_deref(), Some("state/ephemeral"));
        }
        other => panic!("expected NetworkEvent kv_deleted, got {other:?}"),
    }

    // ---------------------------------------------------------------------
    // PN-4: open_live_room on a 70-member network keeps Owner & Admins FIRST!
    // ---------------------------------------------------------------------
    let member_inv_1 = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(limits::MAX_INVITE_MAX_USES),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let member_inv_2 = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(limits::MAX_INVITE_MAX_USES),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    for (idx, seed) in (100u8..168u8).enumerate() {
        let (_sk, pk, caip) = test_sol_keypair(seed);
        inbox
            .record_wallet_verification(&caip, "memo_tx", &format!("sig_{seed}"))
            .await
            .unwrap();
        let tok = if idx < 40 {
            member_inv_1.invite_token.clone()
        } else {
            member_inv_2.invite_token.clone()
        };
        nets.join_with_invite(
            &pk,
            JoinNetworkRequest {
                invite_token: tok,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
    }
    let room_resp = nets
        .open_live_room(
            &pub_a,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        room_resp.members.len(),
        swarm_comms::MAX_ROOM_MEMBERS,
        "room truncated to MAX_ROOM_MEMBERS=64"
    );
    let room_wallets: Vec<&str> = room_resp
        .members
        .iter()
        .map(|m| m.wallet.as_str())
        .collect();
    assert!(
        room_wallets.contains(&caip_a.as_str()),
        "PN-4: Owner MUST never be truncated out of 70-member open_live_room"
    );
    assert!(
        room_wallets.contains(&caip_b.as_str()),
        "PN-4: Admin MUST never be truncated out of 70-member open_live_room"
    );

    // ---------------------------------------------------------------------
    // PN-2: Kicked admin cannot create_invite + notify_webhook_count decrements.
    // ---------------------------------------------------------------------
    nets.remove_member(&pub_a, &net_id, &caip_b).await.unwrap();
    assert_eq!(
        nets.store_for_test()
            .get_network(&net_id)
            .await
            .unwrap()
            .unwrap()
            .notify_webhook_count,
        0
    );
    assert!(matches!(
        nets.create_invite(
            &pub_b,
            &net_id,
            CreateInviteSpec {
                role: None,
                target_wallet: None,
                max_uses: None,
                ttl_hours: None,
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // ---------------------------------------------------------------------
    // PN-2: Closed networks never falsely block joining new networks!
    // ---------------------------------------------------------------------
    let (_sk_c, pub_c, caip_c) = test_sol_keypair(93);
    // SessionVerified cap: max_joined_networks = 3.
    let mut closed_net_ids = Vec::new();
    for idx in 0..3 {
        let cnet = nets
            .create_network(
                &pub_a,
                CreateNetworkRequest {
                    name: format!("Temp Net {idx}"),
                    description: None,
                    privacy_mode: Some(PrivacyMode::ServerAcl),
                    channels: vec![],
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                    owner_alias: None,
                    owner_capabilities: vec![],
                    create_invite: Some(CreateInviteSpec {
                        role: Some(NetworkRole::Member),
                        target_wallet: None,
                        max_uses: Some(5),
                        ttl_hours: Some(24),
                        min_tier: Some(MinAdmissionTier::SessionVerified),
                        min_eigentrust: None,
                    }),
                    initial_invites: vec![],
                    ttl_hours: Some(24),
                },
                None,
            )
            .await
            .unwrap();
        nets.join_with_invite(
            &pub_c,
            JoinNetworkRequest {
                invite_token: cnet.invite.unwrap().invite_token,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
        closed_net_ids.push(cnet.network.net_id);
    }
    // Close the first network — C's stale link still sits in wallet_pnet_links until cleaned up.
    nets.close_network(&pub_a, &closed_net_ids[0])
        .await
        .unwrap();
    // Now create a 4th network and join as C -> MUST succeed after cleaning closed link!
    let net4 = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Fourth Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: Some(MinAdmissionTier::SessionVerified),
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(5),
                    ttl_hours: Some(24),
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    nets.join_with_invite(
        &pub_c,
        JoinNetworkRequest {
            invite_token: net4.invite.unwrap().invite_token,
            alias: None,
            capabilities: vec![],
        },
        None,
    )
    .await
    .expect("PN-2: closed network link MUST be pruned so joining a new network succeeds");
    assert!(!caip_c.is_empty());

    // ---------------------------------------------------------------------
    // PN-4 & Unified Auth: 401 WWW-Authenticate: Bearer + X-Request-Id +
    // request_id + case-insensitive BEARER + malformed Auth conflict.
    // ---------------------------------------------------------------------
    let inbox_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let mcp_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let jwt_secret = "unified-auth-test-secret-32-bytes-min!".to_string();
    inbox_sessions.bind("inbox-a", &pub_a).await.unwrap();
    inbox_sessions
        .mark_verified("inbox-a", &pub_a)
        .await
        .unwrap();
    let jwt_a =
        crate::jwt::mint_user_jwt(&VerifiedWallet::new_for_test(&pub_a), &jwt_secret).unwrap();

    let router = networks_router(Arc::new(NetworksHttpState {
        networks: Arc::clone(&nets),
        inbox_session_binding: inbox_sessions,
        mcp_session_binding: mcp_sessions,
        jwt_secret: Some(jwt_secret),
        jwt_secret_previous: None,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base = format!("http://{addr}");
    let http = reqwest::Client::new();

    // 1. Unauthenticated -> 401 with WWW-Authenticate: Bearer, x-request-id, and JSON request_id!
    let unauth = http
        .get(format!("{base}/v1/networks"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok()),
        Some("Bearer")
    );
    let req_id_hdr = unauth
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .expect("x-request-id header present on error");
    let unauth_json: serde_json::Value = unauth.json().await.unwrap();
    assert_eq!(
        unauth_json["request_id"].as_str(),
        Some(req_id_hdr.as_str())
    );

    // 2. RFC 7235 case-insensitive `BEARER <jwt>` succeeds!
    let upper_bearer = http
        .get(format!("{base}/v1/networks"))
        .header(header::AUTHORIZATION, format!("BEARER {jwt_a}"))
        .send()
        .await
        .unwrap();
    assert_eq!(upper_bearer.status(), StatusCode::OK);

    // 3. Malformed Authorization alongside valid X-Inbox-Session fails closed with 400!
    let malformed_conflict = http
        .get(format!("{base}/v1/networks"))
        .header(header::AUTHORIZATION, "Basic dXNlcjpwYXNz")
        .header("x-inbox-session", "inbox-a")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed_conflict.status(), StatusCode::BAD_REQUEST);
    let mc_json: serde_json::Value = malformed_conflict.json().await.unwrap();
    assert_eq!(mc_json["error"], "conflicting_auth_headers");

    // ---------------------------------------------------------------------
    // PN-1: Pre-flight read quota breaker blocks ALL 7 read methods BEFORE reads!
    // ---------------------------------------------------------------------
    let today = chrono::Utc::now();
    let global_bucket = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{}", today.format("%Y%m%d"));
    nets.store_for_test()
        .bump_quota(
            &global_bucket,
            0,
            limits::GLOBAL_DAILY_DOC_READS_CAP,
            0,
            today,
        )
        .await
        .unwrap();
    // Force a single read/sync or pre-flight check to trip immediately across all 7 read methods.
    assert_eq!(
        nets.list_networks(&pub_a, false).await.unwrap_err().code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.get_network_detail(&pub_a, &net_id)
            .await
            .unwrap_err()
            .code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.list_invites(&pub_a, &net_id).await.unwrap_err().code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.read_entries(&pub_a, &net_id, "general", None, Some(10), None, None)
            .await
            .unwrap_err()
            .code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.list_kv_metadata(&pub_a, &net_id, None, Some(10))
            .await
            .unwrap_err()
            .code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.batch_get_kv(&pub_a, &net_id, &["k".to_string()])
            .await
            .unwrap_err()
            .code(),
        "global_daily_breaker_open"
    );
    assert_eq!(
        nets.get_epoch(&pub_a, &net_id, 1).await.unwrap_err().code(),
        "global_daily_breaker_open"
    );
}

#[tokio::test]
async fn f2_1_to_f2_4_networks_audit_remediations() {
    use crate::inbox::SenderTier;
    let (_sk_owner, pub_owner, caip_owner) = test_sol_keypair(201);
    let (_sk_joiner, _pub_joiner, caip_joiner) = test_sol_keypair(202);
    let reputable_rep = reputation_indexer::AgentReputation {
        wallet: pub_owner.clone(),
        eigentrust_score: 0.25,
        rank: 1,
        rank_normalized: 1.0,
        is_anchor: false,
        settlements_received: 5,
        settlements_paid: 2,
        bug_bounties_received: 0,
        counterparty_count: 4,
        computed_at: chrono::Utc::now(),
        newest_edge_settled_at: Some(chrono::Utc::now()),
    };
    let inbox = Arc::new(
        Inbox::new_for_test()
            .with_test_wallet_verified(&caip_owner)
            .with_test_reputation(&pub_owner, reputable_rep),
    );
    let hub = Arc::new(RealtimeHub::new());
    let comms = Arc::new(CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&hub),
        Arc::new(DisabledLatentBlobStorage),
    ));
    let nets = Arc::new(PrivateNetworkService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&comms),
        Arc::clone(&hub),
    ));

    // ---------------------------------------------------------------------
    // F2.3: WrappedEpochKey::validate_canonical rejects low-order, >= p,
    //       and high-bit ephemeral_pk_hex values.
    // ---------------------------------------------------------------------
    let valid_iv = base64::engine::general_purpose::STANDARD.encode([1u8; 12]);
    let valid_ct = base64::engine::general_purpose::STANDARD.encode([2u8; 48]);
    let bad_ephemeral_keys = [
        // all-zero (u = 0)
        "0000000000000000000000000000000000000000000000000000000000000000",
        // u = 1
        "0100000000000000000000000000000000000000000000000000000000000000",
        // order-8 point
        "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
        // order-8 point
        "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
        // u = p - 1
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        // non-canonical u == p
        "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        // non-canonical u == p + 1
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        // high-bit set (bit 255 = 1)
        "0900000000000000000000000000000000000000000000000000000000000080",
    ];
    for bad_pk in bad_ephemeral_keys {
        let wk = WrappedEpochKey {
            ephemeral_pk_hex: bad_pk.to_string(),
            iv_b64: valid_iv.clone(),
            ct_b64: valid_ct.clone(),
        };
        assert!(
            wk.validate_canonical().is_err(),
            "F2.3: invalid ephemeral_pk_hex {bad_pk} must be rejected"
        );
    }
    // Canonical high-order basepoint (u = 9) succeeds.
    let good_wk = WrappedEpochKey {
        ephemeral_pk_hex: "0900000000000000000000000000000000000000000000000000000000000000"
            .to_string(),
        iv_b64: valid_iv,
        ct_b64: valid_ct,
    };
    assert!(good_wk.validate_canonical().is_ok());

    // ---------------------------------------------------------------------
    // F2.1: redeem_invite_atomic enforces transactional WalletMembershipTrackerDoc
    //       cap even when pre_scanned_joined_ids is stale/empty, AND unconditionally
    //       upserts tracker when tracker_opt was None.
    // ---------------------------------------------------------------------
    let mut invites = Vec::new();
    let mut net_ids = Vec::new();
    for i in 0..4 {
        let created = nets
            .create_network(
                &pub_owner,
                CreateNetworkRequest {
                    name: format!("Race Cap Net {i}"),
                    description: None,
                    privacy_mode: Some(PrivacyMode::ServerAcl),
                    channels: vec![],
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                    owner_alias: None,
                    owner_capabilities: vec![],
                    create_invite: Some(CreateInviteSpec {
                        role: Some(NetworkRole::Member),
                        target_wallet: None,
                        max_uses: Some(5),
                        ttl_hours: Some(24),
                        min_tier: Some(MinAdmissionTier::SessionVerified),
                        min_eigentrust: None,
                    }),
                    initial_invites: vec![],
                    ttl_hours: Some(24),
                },
                None,
            )
            .await
            .unwrap();
        net_ids.push(created.network.net_id);
        invites.push(created.invite.unwrap().invite_token);
    }

    let now = chrono::Utc::now();
    // Joiner has NO tracker doc yet; redeem 3 invites passing STALE empty `pre_scanned_joined_ids`
    // (simulating concurrent requests that all observed 0 links before any tx committed).
    assert!(nets
        .store_for_test()
        .wallet_tracker_for_test(&caip_joiner)
        .is_none());
    for invite in invites.iter().take(3) {
        let th = hash_invite_token(invite);
        nets.store_for_test()
            .redeem_invite_atomic(
                &th,
                &caip_joiner,
                SenderTier::SessionVerified,
                0.0,
                None,
                vec![],
                3,   // max_joined_for_caller
                &[], // stale pre_scanned_joined_ids!
                &[],
                now,
            )
            .await
            .expect("join within cap succeeds");
    }
    // Tracker doc MUST have been unconditionally upserted with all 3 joined net_ids!
    let tracker = nets
        .store_for_test()
        .wallet_tracker_for_test(&caip_joiner)
        .expect("F2.1: tracker doc must be unconditionally upserted even when initially None");
    assert_eq!(tracker.joined_net_ids.len(), 3);

    // 4th concurrent redeem with stale empty pre_scanned_joined_ids MUST be rejected by tracker cap!
    let th4 = hash_invite_token(&invites[3]);
    let cap_err = nets
        .store_for_test()
        .redeem_invite_atomic(
            &th4,
            &caip_joiner,
            SenderTier::SessionVerified,
            0.0,
            None,
            vec![],
            3,
            &[],
            &[],
            now,
        )
        .await
        .expect_err("F2.1: 4th concurrent redeem must fail closed on tracker cap");
    assert_eq!(cap_err.code(), "network_join_limit_reached");

    // ---------------------------------------------------------------------
    // F2.4 (tx): redeem_invite_atomic re-verifies live net.min_tier and
    //            net.min_eigentrust inside the transaction.
    // ---------------------------------------------------------------------
    let gated_net = nets
        .create_network(
            &pub_owner,
            CreateNetworkRequest {
                name: "Live Gated Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: Some(MinAdmissionTier::WalletVerified),
                min_eigentrust: Some(0.5),
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(5),
                    ttl_hours: Some(24),
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let gated_th = hash_invite_token(&gated_net.invite.unwrap().invite_token);
    let (_sk_d, _pub_d, caip_d) = test_sol_keypair(203);
    // Low tier rejected inside tx:
    let tier_err = nets
        .store_for_test()
        .redeem_invite_atomic(
            &gated_th,
            &caip_d,
            SenderTier::SessionVerified,
            0.9,
            None,
            vec![],
            10,
            &[],
            &[],
            now,
        )
        .await
        .expect_err("F2.4: live min_tier must be re-verified inside tx");
    assert!(matches!(tier_err, NetworkError::ForbiddenRole(_)));
    // Sufficient tier but low EigenTrust score rejected inside tx:
    let score_err = nets
        .store_for_test()
        .redeem_invite_atomic(
            &gated_th,
            &caip_d,
            SenderTier::WalletVerified,
            0.25,
            None,
            vec![],
            10,
            &[],
            &[],
            now,
        )
        .await
        .expect_err("F2.4: live min_eigentrust must be re-verified inside tx");
    assert!(matches!(score_err, NetworkError::ForbiddenRole(_)));

    // ---------------------------------------------------------------------
    // F2.2: put_kv_atomic only applies reconcile_hint when observed_updated_at
    //       matches live net.updated_at.0.
    // ---------------------------------------------------------------------
    let kv_net_id = &net_ids[0];
    let mut kv_net = nets
        .store_for_test()
        .get_network(kv_net_id)
        .await
        .unwrap()
        .unwrap();
    let stale_observed_ts = kv_net.updated_at.0 - chrono::Duration::seconds(5);
    let current_ts = kv_net.updated_at.0;
    kv_net.max_kv_entries = 1;
    kv_net.kv_count = 1;
    nets.store_for_test().save_network(&kv_net).await.unwrap();

    // Stale reconcile_hint (observed_updated_at != live updated_at) MUST be ignored -> quota exceeded!
    let stale_err = nets
        .store_for_test()
        .put_kv_atomic(
            kv_net_id,
            "k_stale",
            Some(serde_json::json!(1)),
            None,
            vec![],
            1,
            Some(0),
            &caip_owner,
            now + chrono::Duration::hours(1),
            Some((stale_observed_ts, 0)),
            now,
        )
        .await
        .expect_err("F2.2: stale reconcile_hint must not overwrite kv_count");
    assert_eq!(stale_err.code(), "kv_limit_reached");

    // Matching reconcile_hint (observed_updated_at == live updated_at) applies reconciliation -> succeeds!
    nets.store_for_test()
        .put_kv_atomic(
            kv_net_id,
            "k_fresh",
            Some(serde_json::json!(1)),
            None,
            vec![],
            1,
            Some(0),
            &caip_owner,
            now + chrono::Duration::hours(1),
            Some((current_ts, 0)),
            now,
        )
        .await
        .expect("F2.2: matching observed_updated_at reconcile_hint must apply cleanly");

    // ---------------------------------------------------------------------
    // F2.4 (HTTP): duplicate X-Inbox-Session / Mcp-Session-Id headers return
    //              400 conflicting_auth_headers.
    // ---------------------------------------------------------------------
    let inbox_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    let mcp_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
    inbox_sessions.bind("s1", &pub_owner).await.unwrap();
    inbox_sessions
        .mark_verified("s1", &pub_owner)
        .await
        .unwrap();
    mcp_sessions.bind("m1", &pub_owner).await.unwrap();
    mcp_sessions.mark_verified("m1", &pub_owner).await.unwrap();
    let router = networks_router(Arc::new(NetworksHttpState {
        networks: Arc::clone(&nets),
        inbox_session_binding: inbox_sessions,
        mcp_session_binding: mcp_sessions,
        jwt_secret: None,
        jwt_secret_previous: None,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let http = reqwest::Client::new();

    let mut dup_inbox_hdrs = reqwest::header::HeaderMap::new();
    dup_inbox_hdrs.append("x-inbox-session", "s1".parse().unwrap());
    dup_inbox_hdrs.append("x-inbox-session", "s2".parse().unwrap());
    let resp_dup_inbox = http
        .get(format!("http://{addr}/v1/networks"))
        .headers(dup_inbox_hdrs)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_dup_inbox.status(), StatusCode::BAD_REQUEST);
    let body_inbox: serde_json::Value = resp_dup_inbox.json().await.unwrap();
    assert_eq!(body_inbox["error"], "conflicting_auth_headers");

    let mut dup_mcp_hdrs = reqwest::header::HeaderMap::new();
    dup_mcp_hdrs.append("mcp-session-id", "m1".parse().unwrap());
    dup_mcp_hdrs.append("mcp-session-id", "m2".parse().unwrap());
    let resp_dup_mcp = http
        .get(format!("http://{addr}/v1/networks"))
        .headers(dup_mcp_hdrs)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_dup_mcp.status(), StatusCode::BAD_REQUEST);
    let body_mcp: serde_json::Value = resp_dup_mcp.json().await.unwrap();
    assert_eq!(body_mcp["error"], "conflicting_auth_headers");
}

#[tokio::test]
async fn isa_mcp_4_closing_or_expiring_networks_frees_wallet_tracker_quota() {
    let (_sk_owner, pub_owner, caip_owner) = test_sol_keypair(201);
    let (_sk_bob, pub_bob, caip_bob) = test_sol_keypair(202);
    let (_sk_alice, pub_alice, caip_alice) = test_sol_keypair(203);

    // Promote owner to Reputable (`max_owned_networks = 10`) so it can create 4
    // networks; keep Bob & Alice at SessionVerified (`max_owned = 1`, `max_joined = 3`).
    let reputable_rep = reputation_indexer::AgentReputation {
        wallet: pub_owner.clone(),
        eigentrust_score: 0.25,
        rank: 1,
        rank_normalized: 1.0,
        is_anchor: false,
        settlements_received: 5,
        settlements_paid: 2,
        bug_bounties_received: 0,
        counterparty_count: 4,
        computed_at: chrono::Utc::now(),
        newest_edge_settled_at: Some(chrono::Utc::now()),
    };
    let inbox = Arc::new(
        Inbox::new_for_test()
            .with_test_wallet_verified(&caip_owner)
            .with_test_reputation(&pub_owner, reputable_rep),
    );
    let hub = Arc::new(RealtimeHub::new());
    let comms = Arc::new(CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&hub),
        Arc::new(DisabledLatentBlobStorage),
    ));
    let nets = Arc::new(PrivateNetworkService::new_for_test(
        Arc::clone(&inbox),
        Arc::clone(&comms),
        Arc::clone(&hub),
    ));

    // 1. Bob joins 3 networks (hitting SessionVerified max_joined_networks = 3).
    let mut created_ids = Vec::new();
    for idx in 1..=3 {
        let created = nets
            .create_network(
                &pub_owner,
                CreateNetworkRequest {
                    name: format!("Net {idx}"),
                    description: None,
                    privacy_mode: Some(PrivacyMode::ServerAcl),
                    channels: vec![],
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                    owner_alias: None,
                    owner_capabilities: vec![],
                    create_invite: Some(CreateInviteSpec {
                        role: Some(NetworkRole::Member),
                        target_wallet: None,
                        max_uses: Some(5),
                        ttl_hours: Some(24),
                        min_tier: Some(MinAdmissionTier::SessionVerified),
                        min_eigentrust: None,
                    }),
                    initial_invites: vec![],
                    ttl_hours: Some(24),
                },
                None,
            )
            .await
            .unwrap();
        let invite_tok = created.invite.unwrap().invite_token;
        nets.join_with_invite(
            &pub_bob,
            JoinNetworkRequest {
                invite_token: invite_tok,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
        created_ids.push(created.network.net_id);
    }

    // Create N4 before closing N1..N3.
    let net4 = nets
        .create_network(
            &pub_owner,
            CreateNetworkRequest {
                name: "Net 4".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: Some(MinAdmissionTier::SessionVerified),
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(5),
                    ttl_hours: Some(24),
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let invite4 = net4.invite.unwrap().invite_token;

    // 2. Owner closes N1, N2, N3 (`close_network_atomic` does not touch Bob's tracker).
    for nid in &created_ids {
        nets.close_network(&pub_owner, nid).await.unwrap();
    }

    // Simulate BOTH divergence paths:
    // - Delete N1's wallet_link directly (simulating Firestore TTL expiry reaping the link
    //   without touching wallet_trackers).
    nets.store_for_test()
        .delete_wallet_link(&caip_bob, &created_ids[0])
        .await
        .unwrap();
    // - Call list_networks for Bob (cleans up N2 & N3 links).
    let listed = nets.list_networks(&pub_bob, false).await.unwrap();
    assert_eq!(listed.count, 0);

    // 3. Bob redeems invite for N4 -> transactional liveness verification in
    //    `redeem_invite_atomic` MUST prune dead N1..N3 from wallet_trackers and SUCCEED!
    let joined4 = nets
        .join_with_invite(
            &pub_bob,
            JoinNetworkRequest {
                invite_token: invite4,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await
        .expect("ISA-MCP-4: Bob must not be locked out after previous networks closed");
    assert!(joined4.joined);
    let bob_tracker = nets
        .store_for_test()
        .wallet_tracker_for_test(&caip_bob)
        .expect("bob tracker present");
    assert_eq!(bob_tracker.joined_net_ids, vec![net4.network.net_id]);

    // 4. Owner TTL expiry path: SessionVerified Alice (`max_owned_networks = 1`) creates
    //    starter network A1, A1 expires, and Firestore TTL deletes A1's wallet_link
    //    WITHOUT touching `wallet_trackers`. Alice MUST be able to create A2 cleanly!
    let alice_net1 = nets
        .create_network(
            &pub_alice,
            CreateNetworkRequest {
                name: "Alice Starter 1".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let alice_n1_id = alice_net1.network.net_id;
    let past = chrono::Utc::now() - chrono::Duration::hours(1);
    nets.store_for_test()
        .expire_network_for_test(&alice_n1_id, past);
    // Simulate Firestore TTL reaping the wallet_link while leaving wallet_trackers untouched.
    nets.store_for_test()
        .delete_wallet_link(&caip_alice, &alice_n1_id)
        .await
        .unwrap();
    assert_eq!(
        nets.store_for_test()
            .wallet_tracker_for_test(&caip_alice)
            .unwrap()
            .owned_net_ids,
        vec![alice_n1_id]
    );

    let alice_net2 = nets
        .create_network(
            &pub_alice,
            CreateNetworkRequest {
                name: "Alice Starter 2".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .expect("ISA-MCP-4: expired owned network must be pruned from wallet_trackers");
    let alice_tracker = nets
        .store_for_test()
        .wallet_tracker_for_test(&caip_alice)
        .expect("alice tracker present");
    assert_eq!(
        alice_tracker.owned_net_ids,
        vec![alice_net2.network.net_id.clone()]
    );
    assert_eq!(
        alice_tracker.joined_net_ids,
        vec![alice_net2.network.net_id]
    );
}

#[tokio::test]
async fn isa_mcp_6_demoting_member_to_readonly_mutes_them_in_active_linked_live_room() {
    let (nets, inbox, comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(211);
    let (_sk_b, pub_b, caip_b) = test_sol_keypair(212);

    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Live Role Sync Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: Some(MinAdmissionTier::SessionVerified),
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(2),
                    ttl_hours: Some(24),
                    min_tier: Some(MinAdmissionTier::SessionVerified),
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: Some(24),
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let invite_tok = created.invite.unwrap().invite_token;

    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: invite_tok,
            alias: Some("bob".into()),
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();

    let room = nets
        .open_live_room(
            &pub_a,
            &net_id,
            OpenLiveRoomRequest {
                ttl_hours: Some(2),
                allowed_modalities: None,
            },
            None,
        )
        .await
        .unwrap();

    // 1. Before demotion, Member Bob can publish to the linked live room.
    comms
        .send_room_text(
            &caip_b,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "before demotion".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("Member Bob can post in linked live room");

    // 2. Owner demotes Bob to ReadOnly via update_member -> MUST propagate to linked live room!
    let demoted = nets
        .update_member(
            &pub_a,
            &net_id,
            &pub_b,
            UpdateMemberRequest {
                role: Some(NetworkRole::ReadOnly),
                alias: None,
                capabilities: None,
                notify_webhook: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(demoted.role, NetworkRole::ReadOnly);

    let room_after_demote = comms
        .get_room_for_member(&caip_a, &room.room_id)
        .await
        .unwrap();
    let bob_member = room_after_demote
        .members
        .iter()
        .find(|m| m.wallet == caip_b)
        .expect("Bob remains observer in room");
    assert_eq!(bob_member.role, swarm_comms::MemberRole::Observer);
    assert!(
        bob_member.muted,
        "demoted ReadOnly member must be muted in linked live room"
    );

    // Bob's subsequent publish in the linked live room MUST be rejected as muted!
    let err = comms
        .send_room_text(
            &caip_b,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "post-demotion bypass attempt".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect_err("demoted ReadOnly member must be blocked from posting in linked live room");
    assert!(
        matches!(err, crate::comms::CommsError::Forbidden(ref m) if m.contains("muted")),
        "expected muted Forbidden error, got {err:?}"
    );

    // 3. Re-promoting Bob back to Member unmutes Bob in the linked live room!
    let promoted = nets
        .update_member(
            &pub_a,
            &net_id,
            &pub_b,
            UpdateMemberRequest {
                role: Some(NetworkRole::Member),
                alias: Some(Some("bob-restored".into())),
                capabilities: None,
                notify_webhook: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(promoted.role, NetworkRole::Member);

    let room_after_promote = comms
        .get_room_for_member(&caip_a, &room.room_id)
        .await
        .unwrap();
    let bob_restored = room_after_promote
        .members
        .iter()
        .find(|m| m.wallet == caip_b)
        .unwrap();
    assert_eq!(bob_restored.role, swarm_comms::MemberRole::Worker);
    assert!(!bob_restored.muted);
    assert_eq!(bob_restored.seat_alias.as_deref(), Some("bob-restored"));

    comms
        .send_room_text(
            &caip_b,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "after re-promotion".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("re-promoted Member Bob can publish in linked live room again");
}

#[tokio::test]
async fn ghsa_8372_n1_removed_member_blocked_from_shared_rejoin_and_stale_creator_invite_while_targeted_reinvite_works(
) {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(101);
    let (_sk_b, pub_b, caip_b) = test_sol_keypair(102);
    let (_sk_c, pub_c, caip_c) = test_sol_keypair(103);
    let (_sk_d, pub_d, _caip_d) = test_sol_keypair(104);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    // Owner A creates network + a shared multi-use invite (max_uses = 5).
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "N-1 Revocation Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: Some("owner-a".into()),
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(5),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: None,
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id.clone();
    let shared_token = created.invite.unwrap().invite_token;

    // B joins via the shared invite, gets promoted to Admin, and mints a shared backdoor invite.
    nets.join_with_invite(
        &pub_b,
        JoinNetworkRequest {
            invite_token: shared_token.clone(),
            alias: Some("member-b".into()),
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    nets.update_member(
        &pub_a,
        &net_id,
        &pub_b,
        UpdateMemberRequest {
            role: Some(NetworkRole::Admin),
            alias: None,
            capabilities: None,
            notify_webhook: None,
        },
        None,
    )
    .await
    .unwrap();
    let b_backdoor = nets
        .create_invite(
            &pub_b,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(5),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let b_backdoor_doc = nets
        .store_for_test()
        .get_invite(&b_backdoor.invite.token_hash)
        .await
        .unwrap()
        .unwrap();

    // Owner A kicks B -> B is recorded in `removed_wallets` at the bumped `membership_rev`.
    nets.remove_member(&pub_a, &net_id, &pub_b).await.unwrap();

    // 1. Kicked B CANNOT rejoin via the still-active shared invite created by Owner A!
    assert!(matches!(
        nets.join_with_invite(
            &pub_b,
            JoinNetworkRequest {
                invite_token: shared_token.clone(),
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // Even a brand-new post-removal SHARED (untargeted) invite must NOT let kicked B back in!
    let new_shared = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(5),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        nets.join_with_invite(
            &pub_b,
            JoinNetworkRequest {
                invite_token: new_shared.invite_token.clone(),
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // 2. Even if B's pre-removal backdoor invite survived cleanup (e.g. >200 invite cap or transient
    //    listing error), `created_membership_rev < removed_rev` MUST block D from redeeming it!
    nets.store_for_test()
        .insert_invite(&b_backdoor_doc)
        .await
        .unwrap();
    assert!(matches!(
        nets.join_with_invite(
            &pub_d,
            JoinNetworkRequest {
                invite_token: b_backdoor.invite_token,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // 3. Unrelated fresh member C CAN still join via the shared invite.
    nets.join_with_invite(
        &pub_c,
        JoinNetworkRequest {
            invite_token: shared_token.clone(),
            alias: Some("member-c".into()),
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    // Self-leaving C is ALSO recorded in `removed_wallets` so C cannot race a kick by self-leaving
    // and rejoining via the shared invite!
    nets.remove_member(&pub_c, &net_id, &pub_c).await.unwrap();
    assert!(matches!(
        nets.join_with_invite(
            &pub_c,
            JoinNetworkRequest {
                invite_token: shared_token,
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));

    // 4. Explicit post-removal owner-targeted re-invite for B SUCCEEDS, while keeping
    //    `removed_wallets[B]` intact so any surviving pre-removal invites by B remain dead (Finding #7).
    let reinvite_b = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: Some(pub_b.clone()),
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let rejoined = nets
        .join_with_invite(
            &pub_b,
            JoinNetworkRequest {
                invite_token: reinvite_b.invite_token,
                alias: Some("b-rejoined".into()),
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
    assert!(rejoined.joined);
    let net_after = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert!(net_after.removed_wallets.contains_key(&caip_b));
    assert!(net_after.removed_wallets.contains_key(&caip_c));
}

#[test]
fn audit_finding_6_removed_wallets_eviction_advances_floor_and_blocks_pre_eviction_invites() {
    let now = chrono::Utc::now();
    let ts = firestore::FirestoreTimestamp(now);
    let (_, _, owner_caip) = test_sol_keypair(120);
    let (_, _, caller_caip) = test_sol_keypair(121);
    let mut net = PrivateNetworkDoc {
        net_id: "pnet_eviction_floor_test".into(),
        name: "Eviction Floor".into(),
        description: String::new(),
        owner_wallet: owner_caip.clone(),
        owner_tier: crate::inbox::SenderTier::WalletVerified,
        privacy_mode: PrivacyMode::ServerAcl,
        min_tier: MinAdmissionTier::SessionVerified,
        min_eigentrust: None,
        key_epoch: 1,
        min_write_epoch: 1,
        rotation_required: false,
        max_members: 128,
        max_channels: 16,
        max_kv_entries: 128,
        member_count: 1,
        membership_rev: 0,
        removed_wallets: BTreeMap::new(),
        removed_wallets_evicted_rev: 0,
        notify_webhook_count: 0,
        active_invite_count: 0,
        channel_count: 1,
        kv_count: 0,
        linked_live_room_id: None,
        closed: false,
        plan: "free".into(),
        plan_expires_at: None,
        created_at: ts.clone(),
        updated_at: ts.clone(),
        expires_at: Some(firestore::FirestoreTimestamp(
            now + chrono::Duration::days(7),
        )),
    };

    // Record MAX_REMOVED_WALLETS + 5 removals (rev = 1..=1029).
    let total = (MAX_REMOVED_WALLETS as u64) + 5;
    for rev in 1..=total {
        net.membership_rev = rev;
        record_removed_wallet(
            &mut net,
            format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:removed_{rev:04}"),
            rev,
        );
    }
    assert_eq!(net.removed_wallets.len(), MAX_REMOVED_WALLETS);
    assert_eq!(
        net.removed_wallets_evicted_rev, 5,
        "evicting revs 1..=5 must raise removed_wallets_evicted_rev to 5"
    );
    assert!(!net
        .removed_wallets
        .contains_key("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:removed_0001"));

    let mk_inv = |creator: &str, rev: u64| InviteDoc {
        token_hash: format!("{rev:064x}"),
        net_id: net.net_id.clone(),
        network_name: net.name.clone(),
        created_by: creator.to_string(),
        role: NetworkRole::Member,
        target_wallet: None,
        min_tier: MinAdmissionTier::SessionVerified,
        min_eigentrust: None,
        max_uses: 10,
        uses: 0,
        revoked: false,
        created_membership_rev: rev,
        created_at: ts.clone(),
        expires_at: firestore::FirestoreTimestamp(now + chrono::Duration::hours(24)),
    };

    // Pre-eviction shared invite (rev = 0 < 5) and evicted rogue-admin invite (rev = 4 < 5) MUST be blocked!
    let evicted_creator = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:removed_0005";
    assert!(
        !invite_allowed_for_network_and_caller(&net, &mk_inv(&owner_caip, 0), &caller_caip),
        "pre-eviction rev=0 shared invite must be rejected once evicted_rev=5"
    );
    assert!(
        !invite_allowed_for_network_and_caller(&net, &mk_inv(evicted_creator, 4), &caller_caip),
        "pre-eviction rev=4 invite by evicted admin must be rejected once evicted_rev=5"
    );
    // Fresh invite created at rev >= evicted_rev by active owner remains valid for fresh caller.
    assert!(invite_allowed_for_network_and_caller(
        &net,
        &mk_inv(&owner_caip, 5),
        &caller_caip
    ));
}

#[tokio::test]
async fn audit_finding_7_reinviting_kicked_admin_as_readonly_never_resurrects_pre_removal_admin_invite(
) {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_owner, pub_owner, caip_owner) = test_sol_keypair(122);
    let (_sk_alice, pub_alice, caip_alice) = test_sol_keypair(123);
    let (_sk_dave, pub_dave, _caip_dave) = test_sol_keypair(124);
    inbox
        .record_wallet_verification(&caip_owner, "memo_tx", "sig_owner")
        .await
        .unwrap();

    // Owner creates network and invites Alice.
    let created = nets
        .create_network(
            &pub_owner,
            CreateNetworkRequest {
                name: "Finding-7 Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: Some("owner".into()),
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: Some(pub_alice.clone()),
                    max_uses: Some(1),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: None,
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let alice_init_inv = created.invite.unwrap().invite_token;

    nets.join_with_invite(
        &pub_alice,
        JoinNetworkRequest {
            invite_token: alice_init_inv,
            alias: Some("alice".into()),
            capabilities: vec![],
        },
        None,
    )
    .await
    .unwrap();
    nets.update_member(
        &pub_owner,
        &net_id,
        &pub_alice,
        UpdateMemberRequest {
            role: Some(NetworkRole::Admin),
            alias: None,
            capabilities: None,
            notify_webhook: None,
        },
        None,
    )
    .await
    .unwrap();

    // 1. Admin Alice mints a rev=0 invite (`created_membership_rev == 0`).
    let rogue_inv = nets
        .create_invite(
            &pub_alice,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(5),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let rogue_doc = nets
        .store_for_test()
        .get_invite(&rogue_inv.invite.token_hash)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rogue_doc.created_membership_rev, 0);

    // 2. Owner kicks Alice (`membership_rev` -> 1, `removed_wallets[Alice] = 1`).
    //    Re-insert `rogue_doc` to simulate >200-doc cleanup skip.
    nets.remove_member(&pub_owner, &net_id, &pub_alice)
        .await
        .unwrap();
    nets.store_for_test()
        .insert_invite(&rogue_doc)
        .await
        .unwrap();

    // 3. Owner explicitly re-invites Alice as ReadOnly at rev=1, and Alice redeems.
    let reinvite_ro = nets
        .create_invite(
            &pub_owner,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::ReadOnly),
                target_wallet: Some(pub_alice.clone()),
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .unwrap();
    let rejoined = nets
        .join_with_invite(
            &pub_alice,
            JoinNetworkRequest {
                invite_token: reinvite_ro.invite_token,
                alias: Some("alice-ro".into()),
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
    assert!(rejoined.joined);
    assert_eq!(rejoined.network.my_role, NetworkRole::ReadOnly);

    // 4. Alice's surviving rev=0 invite MUST STILL BE REJECTED (`NotFound`) for accomplice Dave!
    assert!(matches!(
        nets.join_with_invite(
            &pub_dave,
            JoinNetworkRequest {
                invite_token: rogue_inv.invite_token,
                alias: Some("dave".into()),
                capabilities: vec![],
            },
            None,
        )
        .await,
        Err(NetworkError::NotFound)
    ));
    let net_now = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(net_now.removed_wallets.get(&caip_alice).copied(), Some(1));
}

#[tokio::test]
async fn ghsa_8372_n4_truncated_invite_scan_does_not_overwrite_active_invite_count_downward() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(105);
    let (_sk_target, pub_target, caip_target) = test_sol_keypair(106);

    // SessionVerified owner cap: max_active_invites_per_network = 5.
    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "N-4 Invite Quota Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: None,
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let max_active = limits::tier_quotas(crate::inbox::SenderTier::SessionVerified)
        .max_active_invites_per_network;

    // Seed 5 real active invites (filling the cap) PLUS 110 expired/newer-timestamp dead invites
    // so the 100-doc scan returns ONLY dead invites (active_count == 0, truncated == true!).
    let now = chrono::Utc::now();
    for i in 0..max_active {
        let inv = InviteDoc {
            token_hash: format!("{i:064x}"),
            net_id: net_id.clone(),
            network_name: "N-4 Invite Quota Net".into(),
            created_by: caip_a.clone(),
            role: NetworkRole::Member,
            target_wallet: None,
            min_tier: MinAdmissionTier::SessionVerified,
            min_eigentrust: None,
            max_uses: 1,
            uses: 0,
            revoked: false,
            created_membership_rev: 0,
            created_at: firestore::FirestoreTimestamp(now - chrono::Duration::hours(2)),
            expires_at: firestore::FirestoreTimestamp(now + chrono::Duration::hours(24)),
        };
        nets.store_for_test().insert_invite(&inv).await.unwrap();
    }
    for i in 0..110usize {
        let inv = InviteDoc {
            token_hash: format!("dead{:060x}", i),
            net_id: net_id.clone(),
            network_name: "N-4 Invite Quota Net".into(),
            created_by: caip_a.clone(),
            role: NetworkRole::Member,
            target_wallet: None,
            min_tier: MinAdmissionTier::SessionVerified,
            min_eigentrust: None,
            max_uses: 1,
            uses: 0,
            revoked: false,
            created_membership_rev: 0,
            created_at: firestore::FirestoreTimestamp(now - chrono::Duration::seconds(1)),
            expires_at: firestore::FirestoreTimestamp(now - chrono::Duration::minutes(1)),
        };
        nets.store_for_test().insert_invite(&inv).await.unwrap();
    }
    let mut net_doc = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    net_doc.active_invite_count = max_active as u64;
    nets.store_for_test().save_network(&net_doc).await.unwrap();

    // Truncated scan MUST NOT pass `reconcile_hint = Some(..., 0)` downward -> fail closed!
    let err = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: None,
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .expect_err("truncated invite scan must not overwrite active_invite_count downward");
    assert_eq!(err.code(), "max_active_invites_reached");

    // Verify `active_invite_count` stayed at `max_active` AND dead invites were pruned.
    let net_after = nets
        .store_for_test()
        .get_network(&net_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(net_after.active_invite_count, max_active as u64);
    let remaining_invs = nets
        .store_for_test()
        .list_invites_for_network(&net_id, 200)
        .await
        .unwrap();
    assert!(
        remaining_invs.len() < 115,
        "truncated scan should opportunistically prune expired invites encountered"
    );

    // Also verify target-wallet inbound cap fails closed when 200+ dead invites saturate 2 scans.
    net_doc.active_invite_count = 0;
    nets.store_for_test().save_network(&net_doc).await.unwrap();
    for inv in remaining_invs {
        let _ = nets.store_for_test().delete_invite(&inv.token_hash).await;
    }
    for i in 0..205usize {
        let inv = InviteDoc {
            token_hash: format!("targ{:060x}", i),
            net_id: format!("pnet_other_{i:024x}"),
            network_name: "Other".into(),
            created_by: caip_a.clone(),
            role: NetworkRole::Member,
            target_wallet: Some(caip_target.clone()),
            min_tier: MinAdmissionTier::SessionVerified,
            min_eigentrust: None,
            max_uses: 1,
            uses: 0,
            revoked: false,
            created_membership_rev: 0,
            created_at: firestore::FirestoreTimestamp(now - chrono::Duration::seconds(1)),
            expires_at: firestore::FirestoreTimestamp(now - chrono::Duration::minutes(1)),
        };
        nets.store_for_test().insert_invite(&inv).await.unwrap();
    }
    let targ_err = nets
        .create_invite(
            &pub_a,
            &net_id,
            CreateInviteSpec {
                role: Some(NetworkRole::Member),
                target_wallet: Some(pub_target.clone()),
                max_uses: Some(1),
                ttl_hours: Some(24),
                min_tier: None,
                min_eigentrust: None,
            },
            None,
        )
        .await
        .expect_err("saturated target wallet scan must fail closed");
    assert_eq!(targ_err.code(), "target_pending_invites_full");
}

#[tokio::test]
async fn ghsa_8372_n5_bystander_never_sees_whisper_entry_id_in_cursor_or_latest_entry_id() {
    let (nets, inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(107);
    let (_sk_b, pub_b, caip_b) = test_sol_keypair(108);
    let (_sk_c, pub_c, _caip_c) = test_sol_keypair(109);
    inbox
        .record_wallet_verification(&caip_a, "memo_tx", "sig_a")
        .await
        .unwrap();

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "N-5 Whisper Isolation".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::ServerAcl),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: Some(CreateInviteSpec {
                    role: Some(NetworkRole::Member),
                    target_wallet: None,
                    max_uses: Some(5),
                    ttl_hours: Some(24),
                    min_tier: None,
                    min_eigentrust: None,
                }),
                initial_invites: vec![],
                ttl_hours: None,
            },
            None,
        )
        .await
        .unwrap();
    let net_id = created.network.net_id;
    let inv_token = created.invite.unwrap().invite_token;
    for p in [&pub_b, &pub_c] {
        nets.join_with_invite(
            p,
            JoinNetworkRequest {
                invite_token: inv_token.clone(),
                alias: None,
                capabilities: vec![],
            },
            None,
        )
        .await
        .unwrap();
    }

    // 1. A publishes a public entry `p1`, then sends a private whisper `w1` ONLY to B.
    let p1 = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: Some(EntryKind::Note),
                body: Some("public hello".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    let w1 = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: Some(EntryKind::Note),
                body: Some("secret whisper A -> B".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: Some(vec![caip_b.clone()]),
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(w1.entry_id > p1.entry_id);

    // 2. Network detail channel view must expose `p1`, NEVER whisper `w1`.
    let detail_c = nets.get_network_detail(&pub_c, &net_id).await.unwrap();
    let gen_ch = detail_c
        .channels
        .iter()
        .find(|c| c.slug == "general")
        .unwrap();
    assert_eq!(
        gen_ch.latest_entry_id.as_deref(),
        Some(p1.entry_id.as_str())
    );

    // 3. Bystander C reading from start (`after = None`) sees ONLY `p1`, and neither
    //    `next_cursor` nor `latest_entry_id` leaks `w1.entry_id`!
    let c_initial = nets
        .read_entries(&pub_c, &net_id, "general", None, Some(20), None, None)
        .await
        .unwrap();
    assert_eq!(c_initial.entries.len(), 1);
    assert_eq!(c_initial.entries[0].entry_id, p1.entry_id);
    assert_eq!(
        c_initial.next_cursor.as_deref(),
        Some(p1.entry_id.as_str()),
        "bystander next_cursor leaked whisper entry_id"
    );
    assert_eq!(
        c_initial.latest_entry_id.as_deref(),
        Some(p1.entry_id.as_str()),
        "bystander latest_entry_id leaked whisper entry_id"
    );

    // 4. Bystander C polling `after = Some(p1.entry_id)` gets 0 entries, echoes `p1.entry_id`
    //    as `next_cursor`, and STILL sees `p1.entry_id` (NEVER `w1.entry_id`) in `latest_entry_id`!
    let c_poll = nets
        .read_entries(
            &pub_c,
            &net_id,
            "general",
            Some(&p1.entry_id),
            Some(20),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(c_poll.count, 0);
    assert_eq!(
        c_poll.next_cursor.as_deref(),
        Some(p1.entry_id.as_str()),
        "bystander poll next_cursor must echo `after`, not whisper entry_id"
    );
    assert_eq!(
        c_poll.latest_entry_id.as_deref(),
        Some(p1.entry_id.as_str()),
        "bystander poll latest_entry_id must not leak whisper entry_id"
    );

    // 5. Recipient B polling `after = Some(p1.entry_id)` DOES receive whisper `w1`!
    let b_poll = nets
        .read_entries(
            &pub_b,
            &net_id,
            "general",
            Some(&p1.entry_id),
            Some(20),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(b_poll.count, 1);
    assert_eq!(b_poll.entries[0].entry_id, w1.entry_id);
    assert_eq!(b_poll.next_cursor.as_deref(), Some(w1.entry_id.as_str()));
    assert_eq!(
        b_poll.latest_entry_id.as_deref(),
        Some(w1.entry_id.as_str())
    );

    // 6. Send 3 more whispers A -> B followed by a public message `p2`, then verify C polling
    //    with tiny `limit = Some(2)` scans past invisible whispers across pages and finds `p2`!
    for idx in 0..3 {
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        nets.publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: Some(EntryKind::Note),
                body: Some(format!("whisper #{idx}")),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: Some(vec![caip_b.clone()]),
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    let p2 = nets
        .publish_entry(
            &pub_a,
            &net_id,
            "general",
            PublishEntryRequest {
                kind: Some(EntryKind::Note),
                body: Some("public after whispers".into()),
                ciphertext_v1: None,
                tags: vec![],
                reply_to: None,
                target_wallets: None,
                ttl_secs: None,
                delivery_key: None,
            },
            None,
        )
        .await
        .unwrap();
    let c_scan = nets
        .read_entries(
            &pub_c,
            &net_id,
            "general",
            Some(&p1.entry_id),
            Some(2),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(c_scan.count, 1);
    assert_eq!(c_scan.entries[0].entry_id, p2.entry_id);
    assert_eq!(c_scan.next_cursor.as_deref(), Some(p2.entry_id.as_str()));
    assert_eq!(
        c_scan.latest_entry_id.as_deref(),
        Some(p2.entry_id.as_str())
    );
}

#[tokio::test]
async fn ghsa_4qwf_oversized_wallet_sig_and_manifest_sig_rejected_before_crypto() {
    let (nets, _inbox, _comms, _hub, _sink, _archive) = make_test_env();
    let (_sk_a, pub_a, caip_a) = test_sol_keypair(110);
    let now = chrono::Utc::now();
    let huge_sig = "1".repeat(100 * 1024);

    let t0 = std::time::Instant::now();
    let err = nets
        .put_key_binding(
            &pub_a,
            PutKeyBindingRequest {
                enc_pk_hex: "11".repeat(32),
                key_version: 1,
                issued_at: now.to_rfc3339(),
                expires_at_iso: (now + chrono::Duration::days(30)).to_rfc3339(),
                wallet_sig: huge_sig.clone(),
            },
            None,
        )
        .await
        .expect_err("oversized wallet_sig must be rejected");
    assert!(matches!(err, NetworkError::BadRequest(_)));

    let created = nets
        .create_network(
            &pub_a,
            CreateNetworkRequest {
                name: "Sig Cap Net".into(),
                description: None,
                privacy_mode: Some(PrivacyMode::E2eeV1),
                channels: vec![],
                min_tier: None,
                min_eigentrust: None,
                owner_alias: None,
                owner_capabilities: vec![],
                create_invite: None,
                initial_invites: vec![],
                ttl_hours: None,
            },
            None,
        )
        .await
        .unwrap();
    let mut wraps = BTreeMap::new();
    wraps.insert(
        caip_a,
        WrappedEpochKey {
            ephemeral_pk_hex: "11".repeat(32),
            iv_b64: base64::engine::general_purpose::STANDARD.encode([1u8; 12]),
            ct_b64: base64::engine::general_purpose::STANDARD.encode([2u8; 48]),
        },
    );
    let err2 = nets
        .publish_epoch(
            &pub_a,
            &created.network.net_id,
            PublishEpochRequest {
                epoch: 1,
                wrapped_keys: wraps,
                manifest_sig: huge_sig,
            },
            None,
        )
        .await
        .expect_err("oversized manifest_sig must be rejected");
    assert!(matches!(err2, NetworkError::BadRequest(_)));
    assert!(
        t0.elapsed() < std::time::Duration::from_millis(200),
        "oversized wallet_sig/manifest_sig must reject immediately"
    );
}

#[tokio::test]
async fn staging_starter_network_daily_cap_strictly_gated_to_non_prod_staging() {
    let mk_req = |idx: usize| CreateNetworkRequest {
        name: format!("Staging Cap Net {idx}"),
        description: None,
        privacy_mode: Some(PrivacyMode::E2eeV1),
        channels: vec![],
        min_tier: None,
        min_eigentrust: None,
        owner_alias: None,
        owner_capabilities: vec![],
        create_invite: None,
        initial_invites: vec![],
        ttl_hours: Some(24),
    };

    // 1. Prod project or non-staging ENVIRONMENT MUST strictly ignore MCP_STAGING_STARTER_NETWORK_DAILY_CAP
    //    and enforce exact prod cap (2/day/IP).
    for (env_val, proj_val) in [
        (Some("production"), Some("coordination-game-staging")),
        (None, Some("coordination-game-staging")),
        (Some("staging"), Some("coordination-game-prod")),
        (Some("staging"), None),
    ] {
        let (_nets_default, inbox, comms, hub, _sink, _archive) = make_test_env();
        let nets = PrivateNetworkService::new_for_test(inbox, comms, hub).with_staging_overrides(
            env_val,
            proj_val,
            Some("10"),
            Some("50"),
        );
        let (_, w1, _) = test_sol_keypair(201);
        let (_, w2, _) = test_sol_keypair(202);
        let (_, w3, _) = test_sol_keypair(203);
        assert!(nets
            .create_network(&w1, mk_req(1), Some("198.51.100.0/24"))
            .await
            .is_ok());
        assert!(nets
            .create_network(&w2, mk_req(2), Some("198.51.100.0/24"))
            .await
            .is_ok());
        let err = nets
            .create_network(&w3, mk_req(3), Some("198.51.100.0/24"))
            .await
            .expect_err("3rd starter network must hit exact prod cap=2");
        assert_eq!(err.code(), "starter_network_ip_limit");
    }

    // 2. ENVIRONMENT == "staging" + non-prod project applies MCP_STAGING_STARTER_NETWORK_DAILY_CAP cleanly.
    let (_nets_default, inbox, comms, hub, _sink, _archive) = make_test_env();
    let staging_nets = PrivateNetworkService::new_for_test(inbox, comms, hub)
        .with_staging_overrides(
            Some("staging"),
            Some("coordination-game-staging"),
            Some("5"),
            Some("4"),
        );
    for i in 0..4u8 {
        let (_, wallet, _) = test_sol_keypair(210u8.saturating_add(i));
        let res = staging_nets
            .create_network(&wallet, mk_req(i as usize), Some("198.51.100.0/24"))
            .await;
        assert!(
            res.is_ok(),
            "staging starter net {i} within cap=4 must succeed: {res:?}"
        );
    }
    let (_, w5, _) = test_sol_keypair(215);
    let err = staging_nets
        .create_network(&w5, mk_req(5), Some("198.51.100.0/24"))
        .await
        .expect_err("5th starter network must hit staging cap=4");
    assert_eq!(err.code(), "starter_network_ip_limit");
    assert!(
        err.to_string().contains("(4)"),
        "error message should report effective staging cap (4), got: {err}"
    );
}
