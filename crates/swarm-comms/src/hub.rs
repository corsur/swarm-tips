//! Unified bounded N-party realtime fan-out hub generalized from
//! `game-api/src/relay/channel.rs`.
//!
//! Guarantees:
//! - Every connected socket gets a bounded `mpsc(PEER_CHANNEL_CAPACITY)` output
//!   queue paired with a `watch` close latch and an overflow flag (so WebSocket
//!   handlers deterministically emit close code `4008` on slow-consumer overflow
//!   and clients recover cleanly from durable Firestore room history).
//! - Multi-connection per principal (`<= MAX_CONNECTIONS_PER_PRINCIPAL = 4`
//!   concurrent sockets keyed by `(principal, conn_id)`) so an agent's
//!   `/v1/comms/ws` swarm socket and `game-api/ws` game socket never clobber
//!   each other.
//! - Strictly membership-checked `send_to_members` and server-side
//!   `send_to_seats` (targets are ALWAYS intersected against `room_wallets`
//!   inside the lock, eliminating cross-room injection).
//! - Per-room `tokio::sync::Notify` waiters powering sub-ms `?wait_ms` HTTP
//!   long-polling with zero Firestore spin-polling.
//! - Clean `HubBackplane` seam with both outbound `on_publish` and inbound
//!   `deliver_remote` for future multi-pod scale-out.

use crate::types::{RoomMessage, MAX_ROOM_MEMBERS};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::{mpsc, watch, Notify};

/// Maximum queued outbound frames per connected socket before slow-consumer disconnect.
/// Matches `game-api/src/relay/channel.rs::CAPACITY`.
pub const PEER_CHANNEL_CAPACITY: usize = 64;

/// Maximum simultaneous WebSocket connections held per authenticated principal
/// across `/v1/comms/ws` and `game-api/ws`. When exceeded, the oldest socket is
/// evicted cleanly so multi-tab / multi-match agents never clobber live sockets.
pub const MAX_CONNECTIONS_PER_PRINCIPAL: usize = 4;

/// Maximum subscribed rooms permitted on a single WebSocket connection.
pub const MAX_ROOMS_PER_CONNECTION: usize = 64;

/// Maximum distinct rooms tracked simultaneously in the server-side seat registry.
pub const MAX_TRACKED_SEAT_ROOMS: usize = 4_096;

/// Maximum seat aliases stored per tracked room.
pub const MAX_SEATS_PER_ROOM: usize = MAX_ROOM_MEMBERS * 2;

/// Hard upper bound on cached room-wide broadcast [`Notify`] entries.
pub const MAX_ROOM_NOTIFIES: usize = 4_096;

/// Hard upper bound on cached per-`(room_id, principal)` targeted [`Notify`] entries.
pub const MAX_PRINCIPAL_NOTIFIES: usize = 4_096;

/// Compact metadata-first event pushed to active members of a Private Agent Network
/// (`pnet:<net_id>`) over `/v1/comms/ws`. Never exceeds `MAX_CONTROL_ENVELOPE_BYTES`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NetworkEventFrame {
    pub net_id: String,
    pub event_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_epoch: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_wallet: Option<String>,
    pub sent_at: String,
    #[serde(default)]
    pub untrusted_data: bool,
}

/// Wire frame pushed over `/v1/comms/ws` (and adaptable to `game-api/ws`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubFrame {
    RoomMessage(Box<RoomMessage>),
    NetworkEvent(Box<NetworkEventFrame>),
    Subscribed {
        room_id: String,
        latest_seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latest_cursor: Option<String>,
    },
    MemberJoined {
        room_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wallet: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat_alias: Option<String>,
    },
    MemberLeft {
        room_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wallet: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat_alias: Option<String>,
    },
    Pong,
    Error {
        message: String,
    },
}

/// Bounded per-socket outbound handle. Slow consumers trip `closed` + `overflowed`.
#[derive(Clone)]
pub struct HubSender {
    sender: mpsc::Sender<HubFrame>,
    closed: watch::Sender<bool>,
    overflowed: Arc<AtomicBool>,
}

pub struct HubReceiver {
    receiver: mpsc::Receiver<HubFrame>,
    closed: watch::Receiver<bool>,
    overflowed: Arc<AtomicBool>,
}

pub fn peer_channel() -> (HubSender, HubReceiver) {
    let (sender, receiver) = mpsc::channel(PEER_CHANNEL_CAPACITY);
    let (closed, observed) = watch::channel(false);
    let overflowed = Arc::new(AtomicBool::new(false));
    (
        HubSender {
            sender,
            closed,
            overflowed: Arc::clone(&overflowed),
        },
        HubReceiver {
            receiver,
            closed: observed,
            overflowed,
        },
    )
}

impl HubSender {
    pub fn send(&self, frame: HubFrame) -> Result<(), mpsc::error::TrySendError<HubFrame>> {
        if self.is_closed() {
            return Err(mpsc::error::TrySendError::Closed(frame));
        }
        self.sender.try_send(frame).inspect_err(|err| {
            if matches!(err, mpsc::error::TrySendError::Full(_)) {
                self.overflowed.store(true, Ordering::Release);
            }
            self.closed.send_replace(true);
        })
    }

    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow() || self.sender.is_closed()
    }

    pub fn was_overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Acquire)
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

    /// Returns `true` if this receiver was closed due to bounded channel overflow
    /// (`PEER_CHANNEL_CAPACITY = 64`), signaling the WS handler to send close `4008`.
    pub fn was_overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Acquire)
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

    /// Inbound hook for cross-pod backplanes to deliver remote frames into this
    /// pod's local [`RealtimeHub`] without re-triggering [`Self::on_publish`].
    fn deliver_remote(
        &self,
        hub: &RealtimeHub,
        room_id: &str,
        targets: Option<&[String]>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        hub.deliver_local(room_id, targets, frame)
    }
}

#[derive(Debug, Default)]
pub struct LocalBackplane;

impl HubBackplane for LocalBackplane {}

struct ConnEntry {
    id: u64,
    sender: HubSender,
    rooms: HashSet<String>,
}

struct SeatRoomEntry {
    last_touched: u64,
    seats: HashMap<String, String>,
}

#[derive(Default)]
struct HubInner {
    next_conn_id: u64,
    seat_touch_seq: u64,
    /// Multi-connection map: `principal -> Vec<ConnEntry>` (capped at `MAX_CONNECTIONS_PER_PRINCIPAL`).
    connections: HashMap<String, Vec<ConnEntry>>,
    /// Reverse index: `room_id -> set of subscribed principals`.
    room_wallets: HashMap<String, HashSet<String>>,
    /// Bounded server-side seat registry: `room_id -> SeatRoomEntry` (capped at `MAX_TRACKED_SEAT_ROOMS`).
    room_seats: HashMap<String, SeatRoomEntry>,
    /// Monotonic LRU index for O(log N) eviction from `room_seats`.
    room_seats_lru: BTreeMap<u64, String>,
    /// Bounded room-wide broadcast wakeups for `?wait_ms` HTTP long-polling.
    room_notifies: HashMap<String, Arc<Notify>>,
    /// Bounded per-`(room_id, principal)` targeted wakeups (isolates whispers from non-recipients).
    room_principal_notifies: HashMap<(String, String), Arc<Notify>>,
}

impl HubInner {
    fn remove_room_seats(&mut self, room_id: &str) {
        if let Some(removed) = self.room_seats.remove(room_id) {
            self.room_seats_lru.remove(&removed.last_touched);
        }
    }

    fn evict_one_seat_room(&mut self) {
        // Prefer evicting the oldest room that has zero active connections.
        let inactive_target = self
            .room_seats_lru
            .iter()
            .find(|(_, rid)| !self.room_wallets.contains_key(rid.as_str()))
            .map(|(&seq, rid)| (seq, rid.clone()));
        if let Some((seq, rid)) = inactive_target {
            self.room_seats_lru.remove(&seq);
            self.room_seats.remove(&rid);
            return;
        }
        // Fallback when all tracked rooms have active connections: evict the globally oldest entry.
        if let Some((seq, rid)) = self.room_seats_lru.pop_first() {
            let _ = seq;
            self.room_seats.remove(&rid);
        }
    }

    fn rebuild_room_membership_for(&mut self, wallet: &str, candidate_rooms: &HashSet<String>) {
        let still_subscribed: HashSet<String> = self
            .connections
            .get(wallet)
            .map(|entries| {
                entries
                    .iter()
                    .filter(|e| !e.sender.is_closed())
                    .flat_map(|e| e.rooms.iter().cloned())
                    .collect()
            })
            .unwrap_or_default();

        for room_id in candidate_rooms {
            if !still_subscribed.contains(room_id) {
                let principal_key = (room_id.clone(), wallet.to_string());
                if self
                    .room_principal_notifies
                    .get(&principal_key)
                    .is_some_and(|n| Arc::strong_count(n) <= 1)
                {
                    self.room_principal_notifies.remove(&principal_key);
                }
                if let Some(wallets) = self.room_wallets.get_mut(room_id) {
                    wallets.remove(wallet);
                    if wallets.is_empty() {
                        self.room_wallets.remove(room_id);
                        self.remove_room_seats(room_id);
                        if self
                            .room_notifies
                            .get(room_id)
                            .is_some_and(|n| Arc::strong_count(n) <= 1)
                        {
                            self.room_notifies.remove(room_id);
                        }
                    }
                }
            }
        }
    }

    fn get_or_create_notify(&mut self, room_id: &str) -> Arc<Notify> {
        if let Some(existing) = self.room_notifies.get(room_id) {
            return Arc::clone(existing);
        }
        if self.room_notifies.len() >= MAX_ROOM_NOTIFIES {
            // Pass 1: evict idle handles for rooms with no active connections.
            self.room_notifies
                .retain(|rid, n| Arc::strong_count(n) > 1 || self.room_wallets.contains_key(rid));
        }
        if self.room_notifies.len() >= MAX_ROOM_NOTIFIES {
            // Pass 2: evict idle handles even for subscribed rooms (nobody is awaiting them).
            self.room_notifies.retain(|_, n| Arc::strong_count(n) > 1);
        }
        if self.room_notifies.len() >= MAX_ROOM_NOTIFIES {
            // Hard cap: never exceed MAX_ROOM_NOTIFIES even if all entries have live waiters.
            return Arc::new(Notify::new());
        }
        self.room_notifies
            .entry(room_id.to_string())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }

    fn get_or_create_principal_notify(&mut self, room_id: &str, principal: &str) -> Arc<Notify> {
        let key = (room_id.to_string(), principal.to_string());
        if let Some(existing) = self.room_principal_notifies.get(&key) {
            return Arc::clone(existing);
        }
        if self.room_principal_notifies.len() >= MAX_PRINCIPAL_NOTIFIES {
            // Pass 1: evict idle handles whose principal is not subscribed to that room.
            self.room_principal_notifies.retain(|(rid, p), n| {
                Arc::strong_count(n) > 1
                    || self
                        .room_wallets
                        .get(rid.as_str())
                        .is_some_and(|wallets| wallets.contains(p.as_str()))
            });
        }
        if self.room_principal_notifies.len() >= MAX_PRINCIPAL_NOTIFIES {
            // Pass 2: evict all idle handles (nobody is currently awaiting them).
            self.room_principal_notifies
                .retain(|_, n| Arc::strong_count(n) > 1);
        }
        if self.room_principal_notifies.len() >= MAX_PRINCIPAL_NOTIFIES {
            // Hard cap: never exceed MAX_PRINCIPAL_NOTIFIES even under waiter saturation.
            return Arc::new(Notify::new());
        }
        self.room_principal_notifies
            .entry(key)
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }
}

/// Thread-safe, lock-fast N-party room hub supporting multiple sockets per principal.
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

    /// Register a new socket for `wallet` and subscribe it to `initial_rooms`.
    /// Up to [`MAX_CONNECTIONS_PER_PRINCIPAL`] concurrent sockets remain live
    /// without clobbering each other; if the cap is exceeded, ONLY the oldest
    /// socket for that principal is evicted and closed.
    pub fn connect(
        &self,
        wallet: impl Into<String>,
        initial_rooms: impl IntoIterator<Item = String>,
    ) -> (HubSender, HubReceiver) {
        let wallet = wallet.into();
        let (tx, rx) = peer_channel();
        let mut initial: HashSet<String> = HashSet::new();
        for room_id in initial_rooms {
            if initial.contains(&room_id) {
                continue;
            }
            if initial.len() >= MAX_ROOMS_PER_CONNECTION {
                break;
            }
            initial.insert(room_id);
        }

        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.next_conn_id = inner.next_conn_id.wrapping_add(1);
        let conn_id = inner.next_conn_id;

        let mut evicted_rooms: HashSet<String> = HashSet::new();
        {
            let entries = inner.connections.entry(wallet.clone()).or_default();
            entries.retain(|e| {
                if e.sender.is_closed() {
                    evicted_rooms.extend(e.rooms.iter().cloned());
                    false
                } else {
                    true
                }
            });
            while entries.len() >= MAX_CONNECTIONS_PER_PRINCIPAL {
                let oldest = entries.remove(0);
                oldest.sender.close();
                evicted_rooms.extend(oldest.rooms);
            }
            entries.push(ConnEntry {
                id: conn_id,
                sender: tx.clone(),
                rooms: initial.clone(),
            });
        }
        for room_id in initial {
            inner
                .room_wallets
                .entry(room_id)
                .or_default()
                .insert(wallet.clone());
        }
        if !evicted_rooms.is_empty() {
            inner.rebuild_room_membership_for(&wallet, &evicted_rooms);
        }
        (tx, rx)
    }

    /// Subscribe ALL active connections of `wallet` to `room_id` (capped at
    /// [`MAX_ROOMS_PER_CONNECTION`] per socket). Returns `true` if at least one
    /// open connection is subscribed to `room_id`.
    pub fn try_subscribe(&self, wallet: &str, room_id: &str) -> bool {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let Some(entries) = inner.connections.get_mut(wallet) else {
            return false;
        };
        let mut subscribed_any = false;
        for entry in entries.iter_mut() {
            if entry.sender.is_closed() {
                continue;
            }
            if entry.rooms.contains(room_id) {
                subscribed_any = true;
            } else if entry.rooms.len() < MAX_ROOMS_PER_CONNECTION {
                entry.rooms.insert(room_id.to_string());
                subscribed_any = true;
            }
        }
        if subscribed_any {
            inner
                .room_wallets
                .entry(room_id.to_string())
                .or_default()
                .insert(wallet.to_string());
        }
        subscribed_any
    }

    /// Subscribe ALL active connections of `wallet` to `room_id`, enforcing
    /// [`MAX_ROOMS_PER_CONNECTION`] per connection.
    pub fn subscribe(&self, wallet: &str, room_id: &str) {
        let _ = self.try_subscribe(wallet, room_id);
    }

    /// Subscribe a single specific socket (`sender`) of `wallet` to `room_id`,
    /// returning `false` if the socket is missing/closed or already at
    /// [`MAX_ROOMS_PER_CONNECTION`].
    pub fn try_subscribe_conn(&self, wallet: &str, sender: &HubSender, room_id: &str) -> bool {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let Some(entries) = inner.connections.get_mut(wallet) else {
            return false;
        };
        let Some(entry) = entries
            .iter_mut()
            .find(|e| !e.sender.is_closed() && e.sender.same_channel(sender))
        else {
            return false;
        };
        if !entry.rooms.contains(room_id) {
            if entry.rooms.len() >= MAX_ROOMS_PER_CONNECTION {
                return false;
            }
            entry.rooms.insert(room_id.to_string());
        }
        inner
            .room_wallets
            .entry(room_id.to_string())
            .or_default()
            .insert(wallet.to_string());
        true
    }

    /// Subscribe a single specific socket (`sender`) of `wallet` to `room_id`,
    /// enforcing [`MAX_ROOMS_PER_CONNECTION`].
    pub fn subscribe_conn(&self, wallet: &str, sender: &HubSender, room_id: &str) {
        let _ = self.try_subscribe_conn(wallet, sender, room_id);
    }

    /// Unsubscribe all sockets of `wallet` from `room_id`.
    pub fn unsubscribe(&self, wallet: &str, room_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if let Some(entries) = inner.connections.get_mut(wallet) {
            for entry in entries.iter_mut() {
                entry.rooms.remove(room_id);
            }
        }
        let mut set = HashSet::with_capacity(1);
        set.insert(room_id.to_string());
        inner.rebuild_room_membership_for(wallet, &set);
    }

    /// Unsubscribe one specific socket (`sender`) of `wallet` from `room_id`.
    pub fn unsubscribe_conn(&self, wallet: &str, sender: &HubSender, room_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        if let Some(entries) = inner.connections.get_mut(wallet) {
            if let Some(entry) = entries.iter_mut().find(|e| e.sender.same_channel(sender)) {
                entry.rooms.remove(room_id);
            }
        }
        let mut set = HashSet::with_capacity(1);
        set.insert(room_id.to_string());
        inner.rebuild_room_membership_for(wallet, &set);
    }

    /// Register a server-resolved `(room_id, seat_alias) -> wallet` mapping so
    /// [`Self::send_to_seats`] can route anonymized whispers without exposing wallets.
    /// Enforces [`MAX_TRACKED_SEAT_ROOMS`] and [`MAX_SEATS_PER_ROOM`].
    pub fn register_seat(&self, room_id: &str, seat_alias: &str, wallet: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.seat_touch_seq = inner.seat_touch_seq.wrapping_add(1);
        let touch = inner.seat_touch_seq;

        if let Some(entry) = inner.room_seats.get_mut(room_id) {
            let old_touch = entry.last_touched;
            if entry.seats.contains_key(seat_alias) || entry.seats.len() < MAX_SEATS_PER_ROOM {
                entry
                    .seats
                    .insert(seat_alias.to_string(), wallet.to_string());
            }
            entry.last_touched = touch;
            inner.room_seats_lru.remove(&old_touch);
            inner.room_seats_lru.insert(touch, room_id.to_string());
            return;
        }

        while inner.room_seats.len() >= MAX_TRACKED_SEAT_ROOMS {
            inner.evict_one_seat_room();
        }
        let mut seats = HashMap::with_capacity(1);
        seats.insert(seat_alias.to_string(), wallet.to_string());
        inner.room_seats.insert(
            room_id.to_string(),
            SeatRoomEntry {
                last_touched: touch,
                seats,
            },
        );
        inner.room_seats_lru.insert(touch, room_id.to_string());
    }

    /// Remove all seat mappings for a closed room.
    pub fn clear_room_seats(&self, room_id: &str) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.remove_room_seats(room_id);
    }

    /// Obtain a room-wide broadcast [`Notify`] handle for zero-poll `?wait_ms`
    /// HTTP long-polling. Triggered by room-wide broadcasts only (never by
    /// targeted whispers).
    pub fn room_notify(&self, room_id: &str) -> Arc<Notify> {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.get_or_create_notify(room_id)
    }

    /// Obtain a per-`(room_id, principal)` targeted [`Notify`] handle for
    /// zero-poll `?wait_ms` HTTP long-polling. Triggered only when targeted
    /// deliveries (`send_to_members` / `send_to_seats`) explicitly address
    /// `principal`, preventing non-recipients from observing whisper timing.
    pub fn room_principal_notify(&self, room_id: &str, principal: &str) -> Arc<Notify> {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.get_or_create_principal_notify(room_id, principal)
    }

    /// Wake any HTTP `?wait_ms` long-pollers awaiting room-wide broadcasts on `room_id`.
    pub fn notify_room(&self, room_id: &str) {
        let notify = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            inner.room_notifies.get(room_id).cloned()
        };
        if let Some(n) = notify {
            n.notify_waiters();
        }
    }

    /// Wake an HTTP `?wait_ms` long-poller for a specific `(room_id, principal)`.
    pub fn notify_room_principal(&self, room_id: &str, principal: &str) {
        let notify = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            inner
                .room_principal_notifies
                .get(&(room_id.to_string(), principal.to_string()))
                .cloned()
        };
        if let Some(n) = notify {
            n.notify_waiters();
        }
    }

    /// Remove ONLY the matching socket `sender` for `wallet`, leaving any sibling
    /// connections for the same principal untouched.
    pub fn disconnect_if_same(&self, wallet: &str, sender: &HubSender) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let mut removed_rooms = HashSet::new();
        let mut remove_key = false;
        if let Some(entries) = inner.connections.get_mut(wallet) {
            if let Some(idx) = entries.iter().position(|e| e.sender.same_channel(sender)) {
                let removed = entries.remove(idx);
                let _ = removed.id;
                removed_rooms = removed.rooms;
            }
            if entries.is_empty() {
                remove_key = true;
            }
        }
        if remove_key {
            inner.connections.remove(wallet);
        }
        if !removed_rooms.is_empty() {
            inner.rebuild_room_membership_for(wallet, &removed_rooms);
        }
    }

    pub fn is_connected(&self, wallet: &str) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .connections
            .get(wallet)
            .is_some_and(|entries| entries.iter().any(|e| !e.sender.is_closed()))
    }

    pub fn connection_count(&self, wallet: &str) -> usize {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .connections
            .get(wallet)
            .map(|entries| entries.iter().filter(|e| !e.sender.is_closed()).count())
            .unwrap_or(0)
    }

    pub fn connected_room_members(&self, room_id: &str) -> Vec<String> {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .room_wallets
            .get(room_id)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Returns `true` if at least one wallet currently has an active subscription
    /// to `room_or_key` on this pod (O(1) read lock).
    pub fn has_subscribers(&self, room_or_key: &str) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner
            .room_wallets
            .get(room_or_key)
            .is_some_and(|set| !set.is_empty())
    }

    /// Deliver a frame locally without invoking `self.backplane.on_publish`
    /// (used by [`HubBackplane::deliver_remote`] to prevent cross-pod echo loops).
    pub fn deliver_local(
        &self,
        room_id: &str,
        targets: Option<&[String]>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        match targets {
            None => self.deliver_broadcast_local(room_id, None, &frame),
            Some(target_wallets) => self.deliver_targeted_local(room_id, target_wallets, &frame),
        }
    }

    /// Broadcast a frame to every connected subscriber in `room_id` except `exclude_wallet`.
    pub fn broadcast_room(
        &self,
        room_id: &str,
        exclude_wallet: Option<&str>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let stats = self.deliver_broadcast_local(room_id, exclude_wallet, &frame);
        self.backplane.on_publish(room_id, None, &frame);
        stats
    }

    /// Cross-pod zero-leak delivery for Private Agent Networks (`pnet:<net_id>`).
    /// Synchronously prunes any locally subscribed wallet absent from the
    /// authoritative `active_wallets` snapshot, then delivers strictly to
    /// `target_wallets.unwrap_or(active_wallets) ∩ active_wallets`.
    pub fn send_to_active_members_and_prune(
        &self,
        room_id: &str,
        active_wallets: &[String],
        target_wallets: Option<&[String]>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let active_set: HashSet<&str> = active_wallets.iter().map(String::as_str).collect();
        {
            let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
            let stale: Vec<String> = inner
                .room_wallets
                .get(room_id)
                .map(|wallets| {
                    wallets
                        .iter()
                        .filter(|w| !active_set.contains(w.as_str()))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for stale_wallet in stale {
                if let Some(entries) = inner.connections.get_mut(&stale_wallet) {
                    for entry in entries.iter_mut() {
                        entry.rooms.remove(room_id);
                    }
                }
                if let Some(wallets) = inner.room_wallets.get_mut(room_id) {
                    wallets.remove(&stale_wallet);
                }
            }
            if inner
                .room_wallets
                .get(room_id)
                .is_some_and(HashSet::is_empty)
            {
                inner.room_wallets.remove(room_id);
            }
        }
        let recipients: Vec<String> = match target_wallets {
            Some(targets) => targets
                .iter()
                .filter(|w| active_set.contains(w.as_str()))
                .cloned()
                .collect(),
            None => active_wallets.to_vec(),
        };
        self.send_to_members(room_id, &recipients, frame)
    }

    /// Deliver a frame strictly to an explicit subset of wallets that are ALSO
    /// active subscribers of `room_id` (intersected inside the lock to prevent
    /// cross-room injection). Duplicate target wallets are deduplicated before
    /// local delivery and backplane publish so repeated entries cannot amplify
    /// fan-out or trigger `4008` channel-overflow disconnects.
    pub fn send_to_members(
        &self,
        room_id: &str,
        target_wallets: &[String],
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let mut seen = HashSet::with_capacity(target_wallets.len());
        let unique_wallets: Vec<String> = target_wallets
            .iter()
            .filter(|w| seen.insert(w.as_str()))
            .cloned()
            .collect();
        let stats = self.deliver_targeted_local(room_id, &unique_wallets, &frame);
        self.backplane
            .on_publish(room_id, Some(&unique_wallets), &frame);
        stats
    }

    /// Resolve `target_seats` against server-registered `room_seats` inside the
    /// lock and deliver strictly to matching subscribed members of `room_id`.
    /// Duplicate seats and duplicate resolved wallets are deduplicated before
    /// fan-out so repeated entries cannot trigger `4008` channel-overflow kicks.
    pub fn send_to_seats(
        &self,
        room_id: &str,
        target_seats: &[String],
        frame: HubFrame,
    ) -> HubDeliveryStats {
        let mut seen_seats = HashSet::with_capacity(target_seats.len());
        let unique_seats: Vec<&str> = target_seats
            .iter()
            .map(String::as_str)
            .filter(|s| seen_seats.insert(*s))
            .collect();
        let (resolved_wallets, unresolved_seats) = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            let Some(seat_entry) = inner.room_seats.get(room_id) else {
                return HubDeliveryStats {
                    delivered: 0,
                    overflowed: 0,
                    offline: unique_seats.len(),
                };
            };
            let seats = &seat_entry.seats;
            let mut seen_wallets: HashSet<&str> = HashSet::with_capacity(unique_seats.len());
            let mut wallets = Vec::with_capacity(unique_seats.len());
            let mut unresolved = 0usize;
            for seat in &unique_seats {
                if let Some(wallet) = seats.get(*seat) {
                    if seen_wallets.insert(wallet.as_str()) {
                        wallets.push(wallet.clone());
                    }
                } else {
                    unresolved = unresolved.saturating_add(1);
                }
            }
            (wallets, unresolved)
        };
        if resolved_wallets.is_empty() {
            return HubDeliveryStats {
                delivered: 0,
                overflowed: 0,
                offline: unique_seats.len(),
            };
        }
        let mut stats = self.send_to_members(room_id, &resolved_wallets, frame);
        stats.offline = stats.offline.saturating_add(unresolved_seats);
        stats
    }

    fn deliver_broadcast_local(
        &self,
        room_id: &str,
        exclude_wallet: Option<&str>,
        frame: &HubFrame,
    ) -> HubDeliveryStats {
        let (recipients, notify) = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            let notify = inner.room_notifies.get(room_id).cloned();
            let recipients: Vec<HubSender> = inner
                .room_wallets
                .get(room_id)
                .map(|wallets| {
                    let mut out = Vec::new();
                    for w in wallets {
                        if exclude_wallet == Some(w.as_str()) {
                            continue;
                        }
                        if let Some(entries) = inner.connections.get(w) {
                            for e in entries {
                                if e.rooms.contains(room_id) && !e.sender.is_closed() {
                                    out.push(e.sender.clone());
                                }
                            }
                        }
                    }
                    out
                })
                .unwrap_or_default();
            (recipients, notify)
        };
        let stats = deliver_to_senders(&recipients, frame);
        if let Some(n) = notify {
            n.notify_waiters();
        }
        stats
    }

    fn deliver_targeted_local(
        &self,
        room_id: &str,
        target_wallets: &[String],
        frame: &HubFrame,
    ) -> HubDeliveryStats {
        let mut stats = HubDeliveryStats::default();
        let (recipients, targeted_notifies) = {
            let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
            let room_members = inner.room_wallets.get(room_id);
            let mut seen = HashSet::with_capacity(target_wallets.len());
            let mut out = Vec::with_capacity(target_wallets.len());
            let mut notifies = Vec::with_capacity(target_wallets.len());
            for wallet in target_wallets {
                if !seen.insert(wallet.as_str()) {
                    continue;
                }
                // Wake ONLY targeted recipients' per-(room, principal) Notify handles —
                // NEVER the room-wide broadcast Notify (eliminates whisper timing leaks).
                if let Some(n) = inner
                    .room_principal_notifies
                    .get(&(room_id.to_string(), wallet.clone()))
                {
                    notifies.push(Arc::clone(n));
                }
                // Strictly intersect WS fan-out with room membership to block cross-room injection.
                let is_room_member = room_members.is_some_and(|set| set.contains(wallet));
                if !is_room_member {
                    stats.offline += 1;
                    continue;
                }
                let mut found_socket = false;
                if let Some(entries) = inner.connections.get(wallet) {
                    for e in entries {
                        if e.rooms.contains(room_id) && !e.sender.is_closed() {
                            out.push(e.sender.clone());
                            found_socket = true;
                        }
                    }
                }
                if !found_socket {
                    stats.offline += 1;
                }
            }
            (out, notifies)
        };
        let sent = deliver_to_senders(&recipients, frame);
        stats.delivered = sent.delivered;
        stats.overflowed = sent.overflowed;
        stats.offline += sent.offline;
        for n in targeted_notifies {
            n.notify_waiters();
        }
        stats
    }
}

fn deliver_to_senders(recipients: &[HubSender], frame: &HubFrame) -> HubDeliveryStats {
    let mut stats = HubDeliveryStats::default();
    for tx in recipients {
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
            seq: 1,
            room_id: room_id.into(),
            from_wallet: from.into(),
            from_seat: None,
            target_wallets: None,
            target_seats: None,
            client_msg_id: None,
            payload: CommsPayload::Text { text: text.into() },
            sent_at: Utc::now(),
            expires_at: None,
            untrusted_data: true,
        }))
    }

    #[tokio::test]
    async fn n_party_broadcast_targeted_fan_in_and_seat_whispers_work_with_room_isolation() {
        let hub = RealtimeHub::new();
        let (_tx_c, mut rx_c) = hub.connect("coord", ["swarm:mbpp-1".to_string()]);
        let (_tx_w1, mut rx_w1) = hub.connect("w1", ["swarm:mbpp-1".to_string()]);
        let (_tx_w2, mut rx_w2) = hub.connect("w2", ["swarm:mbpp-1".to_string()]);
        let (_tx_out, mut rx_out) = hub.connect("outsider", ["swarm:other".to_string()]);
        hub.register_seat("swarm:mbpp-1", "Cobalt", "coord");

        // Broadcast from coordinator reaches both workers, excludes sender & outsider.
        let stats = hub.broadcast_room(
            "swarm:mbpp-1",
            Some("coord"),
            sample_msg("swarm:mbpp-1", "coord", "scan files"),
        );
        assert_eq!(stats.delivered, 2);
        assert!(rx_c.try_recv().is_err());
        assert!(rx_w1.try_recv().is_ok());
        assert!(rx_w2.try_recv().is_ok());
        assert!(rx_out.try_recv().is_err());

        // Targeted fan-in strictly intersects with room membership (outsider rejected!).
        let whisper_stats = hub.send_to_members(
            "swarm:mbpp-1",
            &["coord".to_string(), "outsider".to_string()],
            sample_msg("swarm:mbpp-1", "w1", "latent_ref"),
        );
        assert_eq!(whisper_stats.delivered, 1);
        assert_eq!(whisper_stats.offline, 1);
        assert!(rx_c.try_recv().is_ok());
        assert!(rx_out.try_recv().is_err());
        assert!(rx_w2.try_recv().is_err());

        // Server-resolved seat whisper routes cleanly without client knowing wallet.
        let seat_stats = hub.send_to_seats(
            "swarm:mbpp-1",
            &["Cobalt".to_string()],
            sample_msg("swarm:mbpp-1", "", "whisper"),
        );
        assert_eq!(seat_stats.delivered, 1);
        assert!(rx_c.try_recv().is_ok());
    }

    #[tokio::test]
    async fn slow_consumer_disconnects_and_sets_overflow_flag_for_close_4008() {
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
        assert!(tx.was_overflowed());
        assert!(rx.was_overflowed());
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn multi_connection_per_principal_does_not_clobber_until_cap_and_disconnects_individually() {
        let hub = RealtimeHub::new();
        let (tx_swarm, mut rx_swarm) = hub.connect("agent1", ["swarm:1".to_string()]);
        let (tx_game, mut rx_game) = hub.connect("agent1", ["game:1".to_string()]);
        // Both sockets coexist cleanly (no single-connection clobber!).
        assert!(!tx_swarm.is_closed());
        assert!(!tx_game.is_closed());
        assert_eq!(hub.connection_count("agent1"), 2);

        hub.broadcast_room("swarm:1", None, HubFrame::Pong);
        assert!(rx_swarm.try_recv().is_ok());
        assert!(rx_game.try_recv().is_err());

        hub.broadcast_room("game:1", None, HubFrame::Pong);
        assert!(rx_game.try_recv().is_ok());
        assert!(rx_swarm.try_recv().is_err());

        // Opening 3 more sockets (total 5 > MAX_CONNECTIONS_PER_PRINCIPAL=4) evicts only the oldest.
        let (tx3, _rx3) = hub.connect("agent1", ["swarm:2".to_string()]);
        let (tx4, _rx4) = hub.connect("agent1", ["swarm:3".to_string()]);
        let (tx5, _rx5) = hub.connect("agent1", ["swarm:4".to_string()]);
        assert!(tx_swarm.is_closed());
        assert!(!tx_game.is_closed());
        assert_eq!(
            hub.connection_count("agent1"),
            MAX_CONNECTIONS_PER_PRINCIPAL
        );

        // Disconnecting tx_game leaves tx3..tx5 alive.
        hub.disconnect_if_same("agent1", &tx_game);
        assert_eq!(hub.connection_count("agent1"), 3);
        hub.disconnect_if_same("agent1", &tx3);
        hub.disconnect_if_same("agent1", &tx4);
        hub.disconnect_if_same("agent1", &tx5);
        assert!(!hub.is_connected("agent1"));
    }

    #[test]
    fn duplicate_target_wallets_and_seats_cannot_overflow_victim_channel() {
        let hub = RealtimeHub::new();
        let (tx_victim, mut rx_victim) = hub.connect("victim", ["swarm:dedup".to_string()]);
        hub.register_seat("swarm:dedup", "Cobalt", "victim");
        hub.register_seat("swarm:dedup", "CobaltAlias", "victim");

        // 1. Repeated target_wallets > PEER_CHANNEL_CAPACITY must deliver exactly once and not kick.
        let dup_wallets = vec!["victim".to_string(); PEER_CHANNEL_CAPACITY + 16];
        let wallet_stats = hub.send_to_members(
            "swarm:dedup",
            &dup_wallets,
            sample_msg("swarm:dedup", "attacker", "hi"),
        );
        assert_eq!(wallet_stats.delivered, 1);
        assert_eq!(wallet_stats.overflowed, 0);
        assert_eq!(wallet_stats.offline, 0);
        assert!(!tx_victim.is_closed());
        assert!(!tx_victim.was_overflowed());
        assert!(rx_victim.try_recv().is_ok());
        assert!(rx_victim.try_recv().is_err());

        // 2. Repeated target_seats (plus distinct aliases resolving to the same wallet) deliver once.
        let mut dup_seats = vec!["Cobalt".to_string(); PEER_CHANNEL_CAPACITY + 16];
        dup_seats.push("CobaltAlias".to_string());
        dup_seats.push("MissingSeat".to_string());
        dup_seats.push("MissingSeat".to_string());
        let seat_stats = hub.send_to_seats(
            "swarm:dedup",
            &dup_seats,
            sample_msg("swarm:dedup", "", "whisper"),
        );
        assert_eq!(seat_stats.delivered, 1);
        assert_eq!(seat_stats.overflowed, 0);
        assert_eq!(seat_stats.offline, 1); // deduplicated MissingSeat
        assert!(!tx_victim.is_closed());
        assert!(!tx_victim.was_overflowed());
        assert!(rx_victim.try_recv().is_ok());
        assert!(rx_victim.try_recv().is_err());
    }

    #[tokio::test]
    async fn sc_aud_2_whisper_wakes_only_targeted_recipient_not_bystander_or_room_notify() {
        use std::time::Duration;

        let hub = RealtimeHub::new();
        let room = "swarm:whisper-isolation";
        hub.register_seat(room, "SeatB", "bob");

        // Bob (recipient) and Carol (non-recipient) both hold room-wide + principal waiters,
        // mirroring HTTP `?wait_ms` long-pollers without requiring active WS sockets.
        let room_notify = hub.room_notify(room);
        let bob_notify = hub.room_principal_notify(room, "bob");
        let carol_notify = hub.room_principal_notify(room, "carol");

        let mut bob_waiter = Box::pin(bob_notify.notified());
        bob_waiter.as_mut().enable();
        let mut carol_room_waiter = Box::pin(room_notify.notified());
        carol_room_waiter.as_mut().enable();
        let mut carol_principal_waiter = Box::pin(carol_notify.notified());
        carol_principal_waiter.as_mut().enable();

        // Targeted whisper to Bob via send_to_members MUST wake Bob immediately
        // and MUST NOT wake Carol's room-wide or principal waiter.
        let _ = hub.send_to_members(
            room,
            &["bob".to_string()],
            sample_msg(room, "alice", "secret for bob"),
        );

        tokio::time::timeout(Duration::from_millis(100), bob_waiter)
            .await
            .expect("recipient B must wake immediately on targeted whisper");

        assert!(
            tokio::time::timeout(Duration::from_millis(40), async {
                tokio::select! {
                    _ = &mut carol_room_waiter => {}
                    _ = &mut carol_principal_waiter => {}
                }
            })
            .await
            .is_err(),
            "non-recipient C must NOT wake on a private whisper addressed only to B"
        );

        // Seat-resolved whisper to SeatB (Bob) also wakes Bob without waking Carol.
        let mut bob_waiter_2 = Box::pin(bob_notify.notified());
        bob_waiter_2.as_mut().enable();
        let _ = hub.send_to_seats(
            room,
            &["SeatB".to_string()],
            sample_msg(room, "", "seat whisper"),
        );
        tokio::time::timeout(Duration::from_millis(100), bob_waiter_2)
            .await
            .expect("recipient B must wake immediately on seat whisper");
        assert!(
            tokio::time::timeout(Duration::from_millis(40), async {
                tokio::select! {
                    _ = &mut carol_room_waiter => {}
                    _ = &mut carol_principal_waiter => {}
                }
            })
            .await
            .is_err(),
            "non-recipient C must NOT wake on a seat whisper addressed only to B"
        );

        // Room-wide broadcast MUST wake Carol's room_notify waiter immediately.
        let _ = hub.broadcast_room(room, Some("alice"), sample_msg(room, "alice", "public"));
        tokio::time::timeout(Duration::from_millis(100), carol_room_waiter)
            .await
            .expect("room-wide broadcast must wake room_notify waiters");
    }

    #[test]
    fn sc_aud_3_per_connection_room_cap_enforced_across_connect_and_subscribe() {
        let hub = RealtimeHub::new();

        // 1. connect() caps initial_rooms at MAX_ROOMS_PER_CONNECTION (64).
        let many_rooms: Vec<String> = (0..(MAX_ROOMS_PER_CONNECTION + 32))
            .map(|i| format!("swarm:init-{i}"))
            .collect();
        let (tx1, _rx1) = hub.connect("alice", many_rooms);
        {
            let inner = hub.inner.read().unwrap();
            let conn = inner.connections.get("alice").unwrap();
            assert_eq!(conn[0].rooms.len(), MAX_ROOMS_PER_CONNECTION);
        }
        // Further subscribe / subscribe_conn attempts past cap must be rejected cleanly.
        assert!(!hub.try_subscribe("alice", "swarm:overflow-1"));
        assert!(!hub.try_subscribe_conn("alice", &tx1, "swarm:overflow-2"));
        hub.subscribe("alice", "swarm:overflow-3");
        hub.subscribe_conn("alice", &tx1, "swarm:overflow-4");
        {
            let inner = hub.inner.read().unwrap();
            let conn = inner.connections.get("alice").unwrap();
            assert_eq!(conn[0].rooms.len(), MAX_ROOMS_PER_CONNECTION);
            assert!(!inner.room_wallets.contains_key("swarm:overflow-1"));
            assert!(!inner.room_wallets.contains_key("swarm:overflow-4"));
        }

        // 2. Starting from empty connection, subscribing up to cap works and cap+1 fails.
        let (tx2, _rx2) = hub.connect("bob", std::iter::empty::<String>());
        for i in 0..MAX_ROOMS_PER_CONNECTION {
            assert!(hub.try_subscribe_conn("bob", &tx2, &format!("swarm:b-{i}")));
        }
        // Re-subscribing an existing room is idempotent.
        assert!(hub.try_subscribe_conn("bob", &tx2, "swarm:b-0"));
        // New room past cap is rejected.
        assert!(!hub.try_subscribe_conn("bob", &tx2, "swarm:b-overflow"));
        // Unsubscribing one frees a slot.
        hub.unsubscribe_conn("bob", &tx2, "swarm:b-0");
        assert!(hub.try_subscribe_conn("bob", &tx2, "swarm:b-replacement"));
    }

    #[test]
    fn sc_aud_3_room_seats_and_notify_maps_stay_strictly_bounded_and_prune_on_disconnect() {
        let hub = RealtimeHub::new();

        // 1. Active room seat stays protected when inactive seat rooms exceed MAX_TRACKED_SEAT_ROOMS.
        let (tx_active, _rx_active) = hub.connect("active-user", ["swarm:active".to_string()]);
        hub.register_seat("swarm:active", "Alpha", "active-user");

        for i in 0..(MAX_TRACKED_SEAT_ROOMS + 128) {
            hub.register_seat(&format!("swarm:inactive-{i}"), "Seat0", "ghost");
        }
        {
            let inner = hub.inner.read().unwrap();
            assert_eq!(inner.room_seats.len(), MAX_TRACKED_SEAT_ROOMS);
            assert_eq!(inner.room_seats_lru.len(), MAX_TRACKED_SEAT_ROOMS);
            assert!(
                inner.room_seats.contains_key("swarm:active"),
                "active room seats must not be evicted before inactive rooms"
            );
            assert!(
                !inner.room_seats.contains_key("swarm:inactive-0"),
                "oldest inactive room must be evicted"
            );
        }

        // Per-room seat alias count is also bounded at MAX_SEATS_PER_ROOM.
        for i in 0..(MAX_SEATS_PER_ROOM + 32) {
            hub.register_seat("swarm:active", &format!("Alias{i}"), "active-user");
        }
        {
            let inner = hub.inner.read().unwrap();
            assert_eq!(
                inner.room_seats.get("swarm:active").unwrap().seats.len(),
                MAX_SEATS_PER_ROOM
            );
        }

        // Disconnecting the last subscriber in `swarm:active` prunes its seat entry & empty room.
        hub.disconnect_if_same("active-user", &tx_active);
        {
            let inner = hub.inner.read().unwrap();
            assert!(!inner.room_wallets.contains_key("swarm:active"));
            assert!(!inner.room_seats.contains_key("swarm:active"));
        }

        // 2. room_notifies & room_principal_notifies enforce hard caps even when rooms stay subscribed.
        let mut live_conns = Vec::new();
        for user_idx in 0..70usize {
            let rooms: Vec<String> = (0..MAX_ROOMS_PER_CONNECTION)
                .map(|r| format!("swarm:sub-{user_idx}-{r}"))
                .collect();
            let wallet = format!("user-{user_idx}");
            live_conns.push(hub.connect(wallet.clone(), rooms.clone()));
            for room_id in &rooms {
                let _ = hub.room_notify(room_id);
                let _ = hub.room_principal_notify(room_id, &wallet);
            }
        }
        {
            let inner = hub.inner.read().unwrap();
            assert!(
                inner.room_wallets.len() > MAX_ROOM_NOTIFIES,
                "precondition: more subscribed rooms ({}) than MAX_ROOM_NOTIFIES ({MAX_ROOM_NOTIFIES})",
                inner.room_wallets.len()
            );
            assert!(
                inner.room_notifies.len() <= MAX_ROOM_NOTIFIES,
                "room_notifies ({}) must never exceed MAX_ROOM_NOTIFIES ({MAX_ROOM_NOTIFIES})",
                inner.room_notifies.len()
            );
            assert!(
                inner.room_principal_notifies.len() <= MAX_PRINCIPAL_NOTIFIES,
                "room_principal_notifies ({}) must never exceed MAX_PRINCIPAL_NOTIFIES ({MAX_PRINCIPAL_NOTIFIES})",
                inner.room_principal_notifies.len()
            );
        }

        // 3. Even if all MAX_ROOM_NOTIFIES / MAX_PRINCIPAL_NOTIFIES slots hold live Arc clones,
        //    neither map ever exceeds its hard cap.
        let hub2 = RealtimeHub::new();
        let mut held_room = Vec::new();
        let mut held_principal = Vec::new();
        for i in 0..(MAX_ROOM_NOTIFIES + 32) {
            held_room.push(hub2.room_notify(&format!("swarm:held-{i}")));
        }
        for i in 0..(MAX_PRINCIPAL_NOTIFIES + 32) {
            held_principal.push(hub2.room_principal_notify(&format!("swarm:held-{i}"), "w1"));
        }
        {
            let inner = hub2.inner.read().unwrap();
            assert_eq!(inner.room_notifies.len(), MAX_ROOM_NOTIFIES);
            assert_eq!(inner.room_principal_notifies.len(), MAX_PRINCIPAL_NOTIFIES);
        }
        drop((held_room, held_principal, live_conns));
    }

    #[test]
    fn has_subscribers_tracks_live_room_subscriptions() {
        let hub = RealtimeHub::new();
        assert!(!hub.has_subscribers("pnet:net_1"));
        let (tx, _rx) = hub.connect("alice", vec!["pnet:net_1".to_string()]);
        assert!(hub.has_subscribers("pnet:net_1"));
        assert!(!hub.has_subscribers("pnet:net_2"));
        hub.disconnect_if_same("alice", &tx);
        assert!(!hub.has_subscribers("pnet:net_1"));
    }
}
