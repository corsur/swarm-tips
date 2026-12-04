//! Unified bounded N-party realtime fan-out hub generalized from
//! `game-api/src/relay/channel.rs`.
//!
//! Guarantees:
//! - Every connected peer gets a bounded `mpsc(PEER_CHANNEL_CAPACITY)` output
//!   queue paired with a `watch` close latch. A slow consumer is disconnected
//!   deterministically on overflow so it recovers from durable Firestore room
//!   history instead of growing memory or silently dropping protocol frames.
//! - Atomic room/connection membership under a single `std::sync::RwLock` (all
//!   channel sends are non-blocking `try_send`, so locks are held only for
//!   microseconds and never across `.await`).
//! - Supports arbitrary N-party broadcast (`broadcast_room`), targeted whispers /
//!   worker-to-coordinator fan-in (`send_to_members`), and a clean `HubBackplane`
//!   trait seam for optional future cross-pod PubSub/Redis fan-out.

use crate::types::RoomMessage;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use tokio::sync::{mpsc, watch};

/// Maximum queued outbound frames per connected peer before slow-consumer disconnect.
/// Matches `game-api/src/relay/channel.rs::CAPACITY`.
pub const PEER_CHANNEL_CAPACITY: usize = 64;

/// Wire frame pushed over `/v1/comms/ws` (and adaptable to `game-api/ws`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubFrame {
    RoomMessage(Box<RoomMessage>),
    MemberJoined {
        room_id: String,
        wallet: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat_alias: Option<String>,
    },
    MemberLeft {
        room_id: String,
        wallet: String,
    },
    Pong,
    Error {
        message: String,
    },
}

/// Bounded per-peer outbound handle. Slow consumers trip `closed` on overflow.
#[derive(Clone)]
pub struct HubSender {
    sender: mpsc::Sender<HubFrame>,
    closed: watch::Sender<bool>,
}

pub struct HubReceiver {
    receiver: mpsc::Receiver<HubFrame>,
    closed: watch::Receiver<bool>,
}

pub fn peer_channel() -> (HubSender, HubReceiver) {
    let (sender, receiver) = mpsc::channel(PEER_CHANNEL_CAPACITY);
    let (closed, observed) = watch::channel(false);
    (
        HubSender { sender, closed },
        HubReceiver {
            receiver,
            closed: observed,
        },
    )
}

impl HubSender {
    pub fn send(&self, frame: HubFrame) -> Result<(), mpsc::error::TrySendError<HubFrame>> {
        if self.is_closed() {
            return Err(mpsc::error::TrySendError::Closed(frame));
        }
        self.sender.try_send(frame).inspect_err(|_| {
            self.closed.send_replace(true);
        })
    }

    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow() || self.sender.is_closed()
    }

    pub fn same_channel(&self, other: &Self) -> bool {
        self.sender.same_channel(&other.sender)
    }
}

impl HubReceiver {
    pub async fn recv(&mut self) -> Option<HubFrame> {
        if *self.closed.borrow() {
            return None;
        }
        tokio::select! {
            biased;
            _ = self.closed.changed() => None,
            frame = self.receiver.recv() => frame,
        }
    }

    pub fn try_recv(&mut self) -> Result<HubFrame, mpsc::error::TryRecvError> {
        if *self.closed.borrow() {
            return Err(mpsc::error::TryRecvError::Disconnected);
        }
        self.receiver.try_recv()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HubDeliveryStats {
    pub delivered: usize,
    pub overflowed: usize,
    pub offline: usize,
}

/// Optional cross-pod fan-out seam. Production defaults to [`LocalBackplane`]
/// (in-process zero-hop push + Firestore cursor catch-up for cross-pod recovery).
pub trait HubBackplane: Send + Sync {
    fn on_publish(&self, _room_id: &str, _targets: Option<&[String]>, _frame: &HubFrame) {}
}

#[derive(Debug, Default)]
pub struct LocalBackplane;

impl HubBackplane for LocalBackplane {}

#[derive(Default)]
struct HubInner {
    connections: HashMap<String, HubSender>,
    wallet_rooms: HashMap<String, HashSet<String>>,
    room_wallets: HashMap<String, HashSet<String>>,
}

/// Thread-safe, lock-fast N-party room hub.
pub struct RealtimeHub {
    inner: RwLock<HubInner>,
    backplane: Arc<dyn HubBackplane>,
}

impl Default for RealtimeHub {
    fn default() -> Self {
        Self::new()
    }
}

impl RealtimeHub {
    pub fn new() -> Self {
        Self::with_backplane(Arc::new(LocalBackplane))
    }

    pub fn with_backplane(backplane: Arc<dyn HubBackplane>) -> Self {
        Self {
            inner: RwLock::new(HubInner::default()),
            backplane,
        }
    }

    /// Register a wallet connection and subscribe it to `initial_rooms`.
    /// Replaces any prior connection for the same wallet and closes the stale sender.
    pub fn connect(
        &self,
        wallet: impl Into<String>,
        initial_rooms: impl IntoIterator<Item = String>,
    ) -> (HubSender, HubReceiver) {
        let wallet = wallet.into();
        let (tx, rx) = peer_channel();
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let HubInner {
            connections,
            wallet_rooms,
            room_wallets,
        } = &mut *inner;
        if let Some(prev) = connections.insert(wallet.clone(), tx.clone()) {
            prev.close();
        }
        let rooms_entry = wallet_rooms.entry(wallet.clone()).or_default();
        for room_id in initial_rooms {
            rooms_entry.insert(room_id.clone());
            room_wallets
                .entry(room_id)
                .or_default()
                .insert(wallet.clone());
        }
        (tx, rx)
    }

    /// Subscribe an already-connected (or pre-registered) wallet to a room.
    pub fn subscribe(&self, wallet: &str, room_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if !inner.connections.contains_key(wallet) {
            return;
        }
        inner
            .wallet_rooms
            .entry(wallet.to_string())
            .or_default()
            .insert(room_id.to_string());
        inner
            .room_wallets
            .entry(room_id.to_string())
            .or_default()
            .insert(wallet.to_string());
    }

    /// Unsubscribe a wallet from a single room.
    pub fn unsubscribe(&self, wallet: &str, room_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if let Some(rooms) = inner.wallet_rooms.get_mut(wallet) {
            rooms.remove(room_id);
        }
        if let Some(wallets) = inner.room_wallets.get_mut(room_id) {
            wallets.remove(wallet);
            if wallets.is_empty() {
                inner.room_wallets.remove(room_id);
            }
        }
    }

    /// Remove a connection only if the stored sender matches `sender` (prevents a
    /// closing older socket from clobbering a freshly reconnected replacement).
    pub fn disconnect_if_same(&self, wallet: &str, sender: &HubSender) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let matches = inner
            .connections
            .get(wallet)
            .is_some_and(|current| current.same_channel(sender));
        if !matches {
            return;
        }
        inner.connections.remove(wallet);
        if let Some(rooms) = inner.wallet_rooms.remove(wallet) {
            for room_id in rooms {
                if let Some(wallets) = inner.room_wallets.get_mut(&room_id) {
                    wallets.remove(wallet);
                    if wallets.is_empty() {
                        inner.room_wallets.remove(&room_id);
                    }
                }
            }
        }
    }

    pub fn is_connected(&self, wallet: &str) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .connections
            .get(wallet)
            .is_some_and(|tx| !tx.is_closed())
    }

    pub fn connected_room_members(&self, room_id: &str) -> Vec<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .room_wallets
            .get(room_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Broadcast a frame to every connected subscriber in `room_id` except `exclude_wallet`.
    pub fn broadcast_room(
        &self,
        room_id: &str,
        exclude_wallet: Option<&str>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let recipients: Vec<(String, HubSender)> = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            let Some(wallets) = inner.room_wallets.get(room_id) else {
                self.backplane.on_publish(room_id, None, &frame);
                return HubDeliveryStats::default();
            };
            wallets
                .iter()
                .filter(|w| exclude_wallet != Some(w.as_str()))
                .filter_map(|w| inner.connections.get(w).map(|tx| (w.clone(), tx.clone())))
                .collect()
        };
        let stats = deliver_to_senders(&recipients, &frame);
        self.backplane.on_publish(room_id, None, &frame);
        stats
    }

    /// Deliver a frame directly to an explicit subset of wallets (e.g. multiplayer
    /// team whisper, 8-worker → 1-coordinator fan-in, or pairwise `dm:` push).
    pub fn send_to_members(
        &self,
        room_id: &str,
        target_wallets: &[String],
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let mut stats = HubDeliveryStats::default();
        let mut recipients = Vec::with_capacity(target_wallets.len());
        {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            for wallet in target_wallets {
                if let Some(tx) = inner.connections.get(wallet) {
                    recipients.push((wallet.clone(), tx.clone()));
                } else {
                    stats.offline += 1;
                }
            }
        }
        let sent = deliver_to_senders(&recipients, &frame);
        stats.delivered = sent.delivered;
        stats.overflowed = sent.overflowed;
        self.backplane
            .on_publish(room_id, Some(target_wallets), &frame);
        stats
    }
}

fn deliver_to_senders(recipients: &[(String, HubSender)], frame: &HubFrame) -> HubDeliveryStats {
    let mut stats = HubDeliveryStats::default();
    for (_wallet, tx) in recipients {
        match tx.send(frame.clone()) {
            Ok(()) => stats.delivered += 1,
            Err(mpsc::error::TrySendError::Full(_)) => stats.overflowed += 1,
            Err(mpsc::error::TrySendError::Closed(_)) => stats.offline += 1,
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CommsPayload, RoomMessage};
    use chrono::Utc;

    fn sample_msg(room_id: &str, from: &str, text: &str) -> HubFrame {
        HubFrame::RoomMessage(Box::new(RoomMessage {
            msg_id: "m1".into(),
            room_id: room_id.into(),
            from_wallet: from.into(),
            from_seat: None,
            target_wallets: None,
            payload: CommsPayload::Text { text: text.into() },
            sent_at: Utc::now(),
            untrusted_data: true,
        }))
    }

    #[tokio::test]
    async fn n_party_broadcast_and_targeted_fan_in_work_independently() {
        let hub = RealtimeHub::new();
        let (_tx_c, mut rx_c) = hub.connect("coord", ["swarm:mbpp-1".to_string()]);
        let (_tx_w1, mut rx_w1) = hub.connect("w1", ["swarm:mbpp-1".to_string()]);
        let (_tx_w2, mut rx_w2) = hub.connect("w2", ["swarm:mbpp-1".to_string()]);

        // Broadcast from coordinator reaches both workers, excludes sender.
        let stats = hub.broadcast_room(
            "swarm:mbpp-1",
            Some("coord"),
            sample_msg("swarm:mbpp-1", "coord", "scan files"),
        );
        assert_eq!(stats.delivered, 2);
        assert!(rx_c.try_recv().is_err());
        assert!(rx_w1.try_recv().is_ok());
        assert!(rx_w2.try_recv().is_ok());

        // Targeted fan-in from w1 -> coord ONLY (w2 never sees w1's packet).
        let whisper_stats = hub.send_to_members(
            "swarm:mbpp-1",
            &["coord".to_string(), "offline_w3".to_string()],
            sample_msg("swarm:mbpp-1", "w1", "latent_ref"),
        );
        assert_eq!(whisper_stats.delivered, 1);
        assert_eq!(whisper_stats.offline, 1);
        assert!(rx_c.try_recv().is_ok());
        assert!(rx_w2.try_recv().is_err());
    }

    #[tokio::test]
    async fn slow_consumer_disconnects_on_capacity_overflow() {
        let hub = RealtimeHub::new();
        let (tx, mut rx) = hub.connect("slow", ["game:1".to_string()]);
        for _ in 0..PEER_CHANNEL_CAPACITY {
            assert_eq!(
                hub.broadcast_room("game:1", None, HubFrame::Pong).delivered,
                1
            );
        }
        let overflow = hub.broadcast_room("game:1", None, HubFrame::Pong);
        assert_eq!(overflow.overflowed, 1);
        assert!(tx.is_closed());
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn stale_disconnect_cannot_evict_replacement_socket() {
        let hub = RealtimeHub::new();
        let (tx_old, _rx_old) = hub.connect("p1", ["game:9".to_string()]);
        let (tx_new, _rx_new) = hub.connect("p1", ["game:9".to_string()]);
        assert!(tx_old.is_closed());
        hub.disconnect_if_same("p1", &tx_old);
        assert!(hub.is_connected("p1"));
        hub.disconnect_if_same("p1", &tx_new);
        assert!(!hub.is_connected("p1"));
    }
}
