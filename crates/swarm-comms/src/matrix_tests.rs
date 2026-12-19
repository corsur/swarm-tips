//! Tier-1 ($0 deterministic) combinatorial matrix over `swarm-comms`:
//!
//!   1. Principal connection fan-out (1..=6 sockets) × eviction invariants at
//!      `MAX_CONNECTIONS_PER_PRINCIPAL = 4`
//!   2. Room membership (Member, NonMember, LeftMember) × delivery mode
//!      (broadcast_room, send_to_members, send_to_seats)
//!   3. Consumer backpressure (0, PEER_CHANNEL_CAPACITY, PEER_CHANNEL_CAPACITY + 1)
//!      verifying deterministic 4008 overflow latch
//!   4. Safetensors latent blob prefix validator across dtype × shape × header size ×
//!      malformed-JSON/truncation defects.

use crate::hub::{HubFrame, RealtimeHub, MAX_CONNECTIONS_PER_PRINCIPAL, PEER_CHANNEL_CAPACITY};
use crate::safetensors::{build_safetensors_bytes, validate_safetensors_prefix, SafetensorsError};
use crate::types::{CommsPayload, RoomMessage, MAX_LATENT_PACKET_BYTES, MIN_LATENT_PACKET_BYTES};
use chrono::Utc;

fn sample_text_msg(room_id: &str, sender: &str, text: &str) -> HubFrame {
    HubFrame::RoomMessage(Box::new(RoomMessage {
        msg_id: format!("m-{room_id}-{sender}"),
        seq: 1,
        room_id: room_id.to_string(),
        from_wallet: sender.to_string(),
        from_seat: None,
        target_wallets: None,
        target_seats: None,
        client_msg_id: None,
        payload: CommsPayload::Text {
            text: text.to_string(),
        },
        sent_at: Utc::now(),
        expires_at: None,
        untrusted_data: true,
    }))
}

#[test]
fn connection_cap_and_eviction_matrix_across_1_to_6_sockets() {
    for total_conns in 1usize..=6 {
        let hub = RealtimeHub::new();
        let mut senders = Vec::with_capacity(total_conns);
        let mut receivers = Vec::with_capacity(total_conns);
        for idx in 0..total_conns {
            let (tx, rx) = hub.connect("principal-a", [format!("swarm:r{idx}")]);
            senders.push(tx);
            receivers.push(rx);
        }

        let expected_active = total_conns.min(MAX_CONNECTIONS_PER_PRINCIPAL);
        let expected_evicted = total_conns.saturating_sub(MAX_CONNECTIONS_PER_PRINCIPAL);
        assert_eq!(
            hub.connection_count("principal-a"),
            expected_active,
            "total_conns={total_conns}"
        );

        for (idx, tx) in senders.iter().enumerate() {
            let should_be_closed = idx < expected_evicted;
            assert_eq!(
                tx.is_closed(),
                should_be_closed,
                "total_conns={total_conns}, socket idx={idx}"
            );
            assert!(
                !tx.was_overflowed(),
                "cap eviction must not set slow-consumer overflow flag"
            );
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(clippy::enum_variant_names)]
enum MembershipCase {
    ActiveMember,
    NonMember,
    DisconnectedMember,
}

#[test]
fn membership_by_delivery_mode_never_leaks_cross_room() {
    let cases = [
        MembershipCase::ActiveMember,
        MembershipCase::NonMember,
        MembershipCase::DisconnectedMember,
    ];

    for case in cases {
        let hub = RealtimeHub::new();
        let room = "swarm:isolation";
        let (tx, mut rx) = match case {
            MembershipCase::ActiveMember | MembershipCase::DisconnectedMember => {
                hub.connect("target", [room.to_string()])
            }
            MembershipCase::NonMember => hub.connect("target", ["swarm:other".to_string()]),
        };
        hub.register_seat(room, "SeatAlpha", "target");

        if matches!(case, MembershipCase::DisconnectedMember) {
            hub.disconnect_if_same("target", &tx);
        }

        let expect_delivered = usize::from(matches!(case, MembershipCase::ActiveMember));

        // 1. broadcast_room
        let s1 = hub.broadcast_room(room, None, HubFrame::Pong);
        assert_eq!(s1.delivered, expect_delivered, "broadcast {case:?}");

        // 2. send_to_members
        let s2 = hub.send_to_members(
            room,
            &["target".to_string()],
            sample_text_msg(room, "peer", "targeted"),
        );
        assert_eq!(s2.delivered, expect_delivered, "send_to_members {case:?}");

        // 3. send_to_seats
        let s3 = hub.send_to_seats(
            room,
            &["SeatAlpha".to_string()],
            sample_text_msg(room, "peer", "seat"),
        );
        assert_eq!(s3.delivered, expect_delivered, "send_to_seats {case:?}");

        let mut received = 0usize;
        while rx.try_recv().is_ok() {
            received += 1;
        }
        assert_eq!(received, expect_delivered * 3, "received count {case:?}");
    }
}

#[test]
fn backpressure_boundary_matrix_sets_overflow_latch_only_past_capacity() {
    for burst in [
        0usize,
        1,
        PEER_CHANNEL_CAPACITY - 1,
        PEER_CHANNEL_CAPACITY,
        PEER_CHANNEL_CAPACITY + 1,
        PEER_CHANNEL_CAPACITY + 8,
    ] {
        let hub = RealtimeHub::new();
        let (tx, mut rx) = hub.connect("consumer", ["swarm:bp".to_string()]);
        let mut overflow_events = 0usize;
        for _ in 0..burst {
            let stats = hub.broadcast_room("swarm:bp", None, HubFrame::Pong);
            overflow_events += stats.overflowed;
        }
        let expected_overflow = burst > PEER_CHANNEL_CAPACITY;
        assert_eq!(tx.was_overflowed(), expected_overflow, "burst={burst}");
        assert_eq!(rx.was_overflowed(), expected_overflow, "burst={burst}");
        assert_eq!(tx.is_closed(), expected_overflow, "burst={burst}");
        if expected_overflow {
            assert_eq!(overflow_events, 1, "overflow disconnects cleanly once");
        } else {
            assert_eq!(overflow_events, 0);
            let mut drained = 0usize;
            while rx.try_recv().is_ok() {
                drained += 1;
            }
            assert_eq!(drained, burst);
        }
    }
}

#[test]
fn safetensors_latent_blob_validation_matrix() {
    let valid_dtypes = [("bf16", 2usize), ("fp16", 2usize), ("f32", 4usize)];
    let shapes: &[&[u32]] = &[&[4, 8], &[16, 16]];

    for (api_dtype, elem_bytes) in valid_dtypes {
        for &shape in shapes {
            let elems: usize = shape.iter().map(|&d| d as usize).product();
            let byte_len = elems * elem_bytes;
            let raw_tensor = vec![0u8; byte_len];
            let blob = build_safetensors_bytes(api_dtype, shape, &raw_tensor, None)
                .expect("build valid safetensors blob");
            let total_size = u64::try_from(blob.len()).expect("len fits u64");

            // Valid blobs within canonical bounds pass with exact tensor metadata.
            if (MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&total_size) {
                let info = validate_safetensors_prefix(&blob, total_size, shape, api_dtype)
                    .unwrap_or_else(|e| panic!("{api_dtype} {shape:?} should pass: {e}"));
                assert_eq!(info.tensor_names, vec!["kv".to_string()]);
                assert_eq!(info.total_data_bytes, byte_len as u64);

                // Wrong dtype must fail with DtypeMismatch.
                let wrong_dtype = if api_dtype == "f32" { "bf16" } else { "f32" };
                assert!(
                    matches!(
                        validate_safetensors_prefix(&blob, total_size, shape, wrong_dtype),
                        Err(SafetensorsError::DtypeMismatch { .. })
                    ),
                    "mismatched dtype {wrong_dtype} vs {api_dtype} must fail"
                );

                // Wrong shape must fail with ShapeMismatch.
                let wrong_shape = [shape[0] + 1, shape[1]];
                assert!(
                    matches!(
                        validate_safetensors_prefix(&blob, total_size, &wrong_shape, api_dtype),
                        Err(SafetensorsError::ShapeMismatch { .. })
                    ),
                    "mismatched shape {wrong_shape:?} vs {shape:?} must fail"
                );
            }

            // Truncating prefix below 8 bytes must always fail cleanly.
            assert!(
                validate_safetensors_prefix(&blob[..4], total_size, shape, api_dtype).is_err(),
                "truncated 4-byte prefix must fail"
            );

            // Claiming total size > MAX_LATENT_PACKET_BYTES must fail with SizeMismatch.
            let oversized = MAX_LATENT_PACKET_BYTES.saturating_add(1);
            assert!(
                matches!(
                    validate_safetensors_prefix(&blob, oversized, shape, api_dtype),
                    Err(SafetensorsError::SizeMismatch(_))
                ),
                "oversized total_size must be rejected"
            );
        }
    }
}
