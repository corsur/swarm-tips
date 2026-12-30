//! Dual Firestore (production) + In-Memory (unit/router tests) persistence layer
//! for Private Agent Networks (`private_networks` / `pnet_*`).
//!
//! Zero composite indexes required across all operations:
//! - Membership checks: O(1) point read `private_networks/{net_id}/pnet_members/{caip10}`
//! - Network listing: single-field `ORDER BY joined_at DESC` on `wallet_pnet_memberships/{caip10}/pnet_links`
//! - Channel reads: single-field `ORDER BY entry_id` on `.../pnet_channels/{slug}/pnet_entries`
//! - KV reads/lists: O(1) point read by `sha256(key)[..32]`; prefix `ORDER BY key ASC` or recency `ORDER BY updated_at DESC`
//! - Invites: O(1) point read by `sha256(token)`; single-field `WHERE net_id ==` or `WHERE target_wallet ==`

use crate::networks::types::*;
use crate::networks::NetworkError;
use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use firestore::{FirestoreDb, FirestoreQueryDirection, FirestoreTimestamp};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct WalletMembershipTrackerDoc {
    #[serde(default)]
    pub(crate) owned_net_ids: Vec<String>,
    #[serde(default)]
    pub(crate) joined_net_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) updated_at: Option<FirestoreTimestamp>,
}

#[derive(Default)]
struct InMemoryStore {
    networks: HashMap<String, PrivateNetworkDoc>,
    members: HashMap<(String, String), NetworkMemberDoc>,
    wallet_links: HashMap<(String, String), WalletNetworkLinkDoc>,
    wallet_trackers: HashMap<String, WalletMembershipTrackerDoc>,
    channels: HashMap<(String, String), NetworkChannelDoc>,
    entries: HashMap<(String, String, String), NetworkEntryDoc>,
    kv: HashMap<(String, String), NetworkKvDoc>,
    epochs: HashMap<(String, u32), EpochBundleDoc>,
    invites: HashMap<String, InviteDoc>,
    quotas: HashMap<String, NetworkQuotaDoc>,
    key_bindings: HashMap<String, KeyBindingDoc>,
    deliveries: HashMap<String, String>,
}

pub struct NetworkStore {
    db: Option<Arc<FirestoreDb>>,
    mem: Mutex<InMemoryStore>,
}

#[derive(Debug, Deserialize)]
struct CountRow {
    total: i64,
}

fn is_expired(ts: Option<&FirestoreTimestamp>, now: DateTime<Utc>) -> bool {
    ts.is_some_and(|t| t.0 <= now)
}

/// Authoritative liveness classification for a network ID recorded in
/// `wallet_trackers` (`ISA-MCP-4`). Used inside `create_network_bundle` and
/// `redeem_invite_atomic` to prune closed/expired/missing networks atomically
/// before enforcing per-wallet owned/joined caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackedNetLiveness {
    ActiveOwned,
    ActiveJoined,
    DeadOrExpired,
}

fn classify_tracked_network(
    net: Option<&PrivateNetworkDoc>,
    wallet: &str,
    now: DateTime<Utc>,
) -> TrackedNetLiveness {
    match net {
        Some(n) if !n.closed && !is_expired(n.expires_at.as_ref(), now) => {
            if n.owner_wallet == wallet {
                TrackedNetLiveness::ActiveOwned
            } else {
                TrackedNetLiveness::ActiveJoined
            }
        }
        _ => TrackedNetLiveness::DeadOrExpired,
    }
}

fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < 0x7f {
            bytes.push(last.saturating_add(1));
            return String::from_utf8(bytes).ok();
        }
    }
    None
}

pub(crate) fn validate_firestore_doc_id(id: &str) -> Result<(), NetworkError> {
    if id.is_empty()
        || id.len() > 1_500
        || id.contains('/')
        || id == "."
        || id == ".."
        || (id.starts_with("__") && id.ends_with("__"))
    {
        return Err(NetworkError::Internal(anyhow::anyhow!(
            "invalid Firestore document id: `{id}`"
        )));
    }
    Ok(())
}

fn epoch_doc_id(epoch: u32) -> String {
    format!("{epoch:010}")
}

fn validate_member_update_tx(
    actor: &NetworkMemberDoc,
    target: &NetworkMemberDoc,
    new_role: Option<NetworkRole>,
    has_alias: bool,
    has_capabilities: bool,
    has_notify_webhook: bool,
) -> Result<(), TxReject> {
    let is_self = actor.wallet == target.wallet;
    let has_any = new_role.is_some() || has_alias || has_capabilities || has_notify_webhook;
    if !is_self && !has_any {
        if !actor.role.can_manage_target(target.role) {
            return Err(TxReject::ForbiddenRole(
                "caller role cannot modify target member".into(),
            ));
        }
        return Err(TxReject::BadRequest(
            "update_member requires at least one field to update".into(),
        ));
    }
    if let Some(nr) = new_role {
        if is_self {
            return Err(TxReject::ForbiddenRole(
                "members cannot change their own role".into(),
            ));
        }
        if nr == NetworkRole::Owner {
            return Err(TxReject::ForbiddenRole(
                "cannot grant owner role via update_member".into(),
            ));
        }
        if !actor.role.can_manage_target(target.role) || nr >= actor.role {
            return Err(TxReject::ForbiddenRole(
                "caller role cannot assign the requested role to target".into(),
            ));
        }
    }
    if has_alias && !is_self && !actor.role.can_manage_target(target.role) {
        return Err(TxReject::ForbiddenRole(
            "cannot update another member's alias".into(),
        ));
    }
    if has_capabilities && !is_self {
        return Err(TxReject::ForbiddenRole(
            "only the member may update their own capabilities".into(),
        ));
    }
    if has_notify_webhook && !is_self {
        return Err(TxReject::ForbiddenRole(
            "only the member may change their own notify_webhook setting".into(),
        ));
    }
    Ok(())
}

enum TxReject {
    NotFound,
    BadRequest(String),
    ForbiddenRole(String),
    Conflict {
        code: &'static str,
        message: String,
        details: Option<serde_json::Value>,
    },
    QuotaExceeded {
        code: &'static str,
        message: String,
    },
}

impl TxReject {
    fn into_err(self) -> NetworkError {
        match self {
            Self::NotFound => NetworkError::NotFound,
            Self::BadRequest(m) => NetworkError::BadRequest(m),
            Self::ForbiddenRole(m) => NetworkError::ForbiddenRole(m),
            Self::Conflict {
                code,
                message,
                details,
            } => NetworkError::Conflict {
                code,
                message,
                details,
            },
            Self::QuotaExceeded { code, message } => NetworkError::QuotaExceeded {
                code,
                message,
                retry_after_secs: None,
            },
        }
    }
}

impl NetworkStore {
    pub fn new(db: Option<Arc<FirestoreDb>>) -> Self {
        Self {
            db,
            mem: Mutex::new(InMemoryStore::default()),
        }
    }

    fn net_parent(db: &FirestoreDb, net_id: &str) -> anyhow::Result<firestore::ParentPathBuilder> {
        db.parent_path(PRIVATE_NETWORKS_COLLECTION, net_id)
            .context("private_networks parent path")
    }

    fn chan_parent(
        db: &FirestoreDb,
        net_id: &str,
        channel: &str,
    ) -> anyhow::Result<firestore::ParentPathBuilder> {
        db.parent_path(PRIVATE_NETWORKS_COLLECTION, net_id)
            .context("private_networks parent path")?
            .at(PNET_CHANNELS_SUBCOLLECTION, channel)
            .context("pnet_channels parent path")
    }

    fn wallet_parent(
        db: &FirestoreDb,
        caip10: &str,
    ) -> anyhow::Result<firestore::ParentPathBuilder> {
        db.parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, caip10)
            .context("wallet_pnet_memberships parent path")
    }

    // -----------------------------------------------------------------------
    // Network CRUD
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub async fn create_network_bundle(
        &self,
        network: &PrivateNetworkDoc,
        owner_member: &NetworkMemberDoc,
        owner_link: &WalletNetworkLinkDoc,
        channels: &[NetworkChannelDoc],
        invites: &[InviteDoc],
        max_owned_networks: usize,
        max_joined_networks: usize,
        pre_scanned_owned_ids: &[String],
        pre_scanned_joined_ids: &[String],
        stale_link_ids: &[String],
        now: DateTime<Utc>,
    ) -> Result<(), NetworkError> {
        validate_firestore_doc_id(&network.net_id)?;
        validate_firestore_doc_id(&owner_member.wallet)?;
        validate_firestore_doc_id(&owner_link.net_id)?;
        for c in channels {
            validate_firestore_doc_id(&c.slug)?;
        }
        for inv in invites {
            validate_firestore_doc_id(&inv.token_hash)?;
        }
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let stale_set: std::collections::HashSet<&str> =
                stale_link_ids.iter().map(String::as_str).collect();
            let mut candidate_ids: std::collections::BTreeSet<String> = pre_scanned_owned_ids
                .iter()
                .chain(pre_scanned_joined_ids.iter())
                .filter(|id| !stale_set.contains(id.as_str()))
                .cloned()
                .collect();
            for (w, nid) in m.wallet_links.keys() {
                if w == &owner_member.wallet && !stale_set.contains(nid.as_str()) {
                    candidate_ids.insert(nid.clone());
                }
            }
            if let Some(tracker) = m.wallet_trackers.get(&owner_member.wallet).cloned() {
                for id in tracker
                    .owned_net_ids
                    .into_iter()
                    .chain(tracker.joined_net_ids)
                {
                    if !stale_set.contains(id.as_str()) {
                        candidate_ids.insert(id);
                    }
                }
            }

            // Transactionally verify liveness of every candidate net ID against
            // `networks` and prune closed/expired/missing entries (`ISA-MCP-4`).
            let mut owned_set: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            let mut joined_set: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            let mut dead_ids: Vec<String> = stale_link_ids.to_vec();
            for id in candidate_ids {
                match classify_tracked_network(m.networks.get(&id), &owner_member.wallet, now) {
                    TrackedNetLiveness::ActiveOwned => {
                        owned_set.insert(id.clone());
                        joined_set.insert(id);
                    }
                    TrackedNetLiveness::ActiveJoined => {
                        joined_set.insert(id);
                    }
                    TrackedNetLiveness::DeadOrExpired => {
                        dead_ids.push(id);
                    }
                }
            }
            for dead_nid in &dead_ids {
                m.wallet_links
                    .remove(&(owner_member.wallet.clone(), dead_nid.clone()));
            }

            let effective_owned = owned_set.len();
            let effective_joined = joined_set.len();
            if effective_owned >= max_owned_networks {
                return Err(NetworkError::QuotaExceeded {
                    code: "max_owned_networks_reached",
                    message: format!(
                        "wallet already owns {effective_owned} active networks (max {max_owned_networks})"
                    ),
                    retry_after_secs: None,
                });
            }
            if effective_joined >= max_joined_networks {
                return Err(NetworkError::QuotaExceeded {
                    code: "max_joined_networks_reached",
                    message: format!(
                        "wallet already belongs to {effective_joined} active networks (max {max_joined_networks})"
                    ),
                    retry_after_secs: None,
                });
            }
            owned_set.insert(network.net_id.clone());
            joined_set.insert(network.net_id.clone());
            m.wallet_trackers.insert(
                owner_member.wallet.clone(),
                WalletMembershipTrackerDoc {
                    owned_net_ids: owned_set.into_iter().collect(),
                    joined_net_ids: joined_set.into_iter().collect(),
                    updated_at: Some(FirestoreTimestamp(now)),
                },
            );
            m.networks.insert(network.net_id.clone(), network.clone());
            m.members.insert(
                (network.net_id.clone(), owner_member.wallet.clone()),
                owner_member.clone(),
            );
            m.wallet_links.insert(
                (owner_member.wallet.clone(), network.net_id.clone()),
                owner_link.clone(),
            );
            for c in channels {
                m.channels
                    .insert((network.net_id.clone(), c.slug.clone()), c.clone());
            }
            for inv in invites {
                m.invites.insert(inv.token_hash.clone(), inv.clone());
            }
            return Ok(());
        };

        let network_owned = network.clone();
        let owner_member_owned = owner_member.clone();
        let owner_link_owned = owner_link.clone();
        let channels_owned = channels.to_vec();
        let invites_owned = invites.to_vec();
        let pre_owned = pre_scanned_owned_ids.to_vec();
        let pre_joined = pre_scanned_joined_ids.to_vec();
        let stale_ids = stale_link_ids.to_vec();

        let outcome: Result<(), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let network_owned = network_owned.clone();
                    let owner_member_owned = owner_member_owned.clone();
                    let owner_link_owned = owner_link_owned.clone();
                    let channels_owned = channels_owned.clone();
                    let invites_owned = invites_owned.clone();
                    let pre_owned = pre_owned.clone();
                    let pre_joined = pre_joined.clone();
                    let stale_ids = stale_ids.clone();
                    Box::pin(async move {
                        let tracker_opt: Option<WalletMembershipTrackerDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .obj()
                            .one(&owner_member_owned.wallet)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let stale_set: std::collections::HashSet<&str> =
                            stale_ids.iter().map(String::as_str).collect();
                        let mut candidate_ids: std::collections::BTreeSet<String> = pre_owned
                            .into_iter()
                            .chain(pre_joined)
                            .filter(|id| !stale_set.contains(id.as_str()))
                            .collect();
                        if let Some(tracker) = tracker_opt {
                            for id in tracker
                                .owned_net_ids
                                .into_iter()
                                .chain(tracker.joined_net_ids)
                            {
                                if !stale_set.contains(id.as_str()) {
                                    candidate_ids.insert(id);
                                }
                            }
                        }

                        // Transactionally verify liveness of every tracked/scanned net ID
                        // against `PRIVATE_NETWORKS_COLLECTION` before enforcing quotas (`ISA-MCP-4`).
                        let mut owned_set: std::collections::BTreeSet<String> =
                            std::collections::BTreeSet::new();
                        let mut joined_set: std::collections::BTreeSet<String> =
                            std::collections::BTreeSet::new();
                        let mut dead_ids: Vec<String> = stale_ids.clone();
                        for id in candidate_ids {
                            let existing_net: Option<PrivateNetworkDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                                .obj()
                                .one(&id)
                                .await
                                .map_err(backoff::Error::Permanent)?;
                            match classify_tracked_network(
                                existing_net.as_ref(),
                                &owner_member_owned.wallet,
                                now,
                            ) {
                                TrackedNetLiveness::ActiveOwned => {
                                    owned_set.insert(id.clone());
                                    joined_set.insert(id);
                                }
                                TrackedNetLiveness::ActiveJoined => {
                                    joined_set.insert(id);
                                }
                                TrackedNetLiveness::DeadOrExpired => {
                                    dead_ids.push(id);
                                }
                            }
                        }

                        if owned_set.len() >= max_owned_networks {
                            return Ok(Err(TxReject::QuotaExceeded {
                                code: "max_owned_networks_reached",
                                message: format!(
                                    "wallet already owns {} active networks (max {max_owned_networks})",
                                    owned_set.len()
                                ),
                            }));
                        }
                        if joined_set.len() >= max_joined_networks {
                            return Ok(Err(TxReject::QuotaExceeded {
                                code: "max_joined_networks_reached",
                                message: format!(
                                    "wallet already belongs to {} active networks (max {max_joined_networks})",
                                    joined_set.len()
                                ),
                            }));
                        }
                        owned_set.insert(network_owned.net_id.clone());
                        joined_set.insert(network_owned.net_id.clone());
                        let next_tracker = WalletMembershipTrackerDoc {
                            owned_net_ids: owned_set.into_iter().collect(),
                            joined_net_ids: joined_set.into_iter().collect(),
                            updated_at: Some(FirestoreTimestamp(now)),
                        };

                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &network_owned.net_id)
                            .map_err(backoff::Error::Permanent)?;
                        let wallet_parent = tx_db
                            .parent_path(
                                WALLET_PNET_MEMBERSHIPS_COLLECTION,
                                &owner_member_owned.wallet,
                            )
                            .map_err(backoff::Error::Permanent)?;

                        for dead_id in &dead_ids {
                            if dead_id != &network_owned.net_id {
                                tx_db
                                    .fluent()
                                    .delete()
                                    .from(PNET_LINKS_SUBCOLLECTION)
                                    .document_id(dead_id)
                                    .parent(&wallet_parent)
                                    .add_to_transaction(tx)
                                    .map_err(backoff::Error::Permanent)?;
                            }
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .document_id(&owner_member_owned.wallet)
                            .object(&next_tracker)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&network_owned.net_id)
                            .object(&network_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_MEMBERS_SUBCOLLECTION)
                            .document_id(&owner_member_owned.wallet)
                            .parent(&net_parent)
                            .object(&owner_member_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_LINKS_SUBCOLLECTION)
                            .document_id(&network_owned.net_id)
                            .parent(&wallet_parent)
                            .object(&owner_link_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        for c in &channels_owned {
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PNET_CHANNELS_SUBCOLLECTION)
                                .document_id(&c.slug)
                                .parent(&net_parent)
                                .object(c)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        for inv in &invites_owned {
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PNET_INVITES_COLLECTION)
                                .document_id(&inv.token_hash)
                                .object(inv)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        Ok(Ok(()))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("create_network_bundle atomic transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn get_network(
        &self,
        net_id: &str,
    ) -> Result<Option<PrivateNetworkDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.networks.get(net_id).cloned());
        };
        db.fluent()
            .select()
            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
            .obj()
            .one(net_id)
            .await
            .context("get private_network")
            .map_err(Into::into)
    }

    pub async fn save_network(&self, doc: &PrivateNetworkDoc) -> Result<(), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.networks.insert(doc.net_id.clone(), doc.clone());
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(PRIVATE_NETWORKS_COLLECTION)
            .document_id(&doc.net_id)
            .object(doc)
            .execute::<()>()
            .await
            .context("update private_network")
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_network_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        name: Option<String>,
        description: Option<String>,
        min_tier: Option<MinAdmissionTier>,
        min_eigentrust: Option<Option<f64>>,
        now: DateTime<Utc>,
    ) -> Result<(PrivateNetworkDoc, NetworkRole), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only network owner or admin may update settings".into(),
                ));
            }
            if let Some(n) = name {
                net.name = n;
            }
            if let Some(d) = description {
                net.description = d;
            }
            if let Some(mt) = min_tier {
                net.min_tier = mt;
            }
            if let Some(me_score) = min_eigentrust {
                net.min_eigentrust = me_score;
            }
            net.updated_at = FirestoreTimestamp(now);
            m.networks.insert(net_id.to_string(), net.clone());
            return Ok((net, actor.role));
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let outcome: Result<(PrivateNetworkDoc, NetworkRole), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let name = name.clone();
                    let description = description.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only network owner or admin may update settings".into(),
                            )));
                        }
                        if let Some(n) = name {
                            net.name = n;
                        }
                        if let Some(d) = description {
                            net.description = d;
                        }
                        if let Some(mt) = min_tier {
                            net.min_tier = mt;
                        }
                        if let Some(me_score) = min_eigentrust {
                            net.min_eigentrust = me_score;
                        }
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((net, actor.role)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("update private_network transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn close_network_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        now: DateTime<Utc>,
    ) -> Result<(PrivateNetworkDoc, NetworkRole), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if actor.role != NetworkRole::Owner {
                return Err(NetworkError::ForbiddenRole(
                    "only the network owner may close the network".into(),
                ));
            }
            net.closed = true;
            net.updated_at = FirestoreTimestamp(now);
            net.expires_at = Some(FirestoreTimestamp(
                now.checked_add_signed(Duration::days(CLOSED_TOMBSTONE_TTL_DAYS))
                    .unwrap_or(now),
            ));
            m.networks.insert(net_id.to_string(), net.clone());
            m.wallet_links
                .remove(&(actor_caip10.to_string(), net_id.to_string()));
            if let Some(tracker) = m.wallet_trackers.get_mut(actor_caip10) {
                tracker.owned_net_ids.retain(|id| id != net_id);
                tracker.joined_net_ids.retain(|id| id != net_id);
                tracker.updated_at = Some(FirestoreTimestamp(now));
            }
            return Ok((net, actor.role));
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let outcome: Result<(PrivateNetworkDoc, NetworkRole), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if actor.role != NetworkRole::Owner {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only the network owner may close the network".into(),
                            )));
                        }
                        net.closed = true;
                        net.updated_at = FirestoreTimestamp(now);
                        net.expires_at = Some(FirestoreTimestamp(
                            now.checked_add_signed(Duration::days(CLOSED_TOMBSTONE_TTL_DAYS))
                                .unwrap_or(now),
                        ));
                        let tracker_opt: Option<WalletMembershipTrackerDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let wallet_parent = tx_db
                            .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &actor_w)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .delete()
                            .from(PNET_LINKS_SUBCOLLECTION)
                            .document_id(&nid)
                            .parent(&wallet_parent)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        if let Some(mut tracker) = tracker_opt {
                            tracker.owned_net_ids.retain(|id| id != &nid);
                            tracker.joined_net_ids.retain(|id| id != &nid);
                            tracker.updated_at = Some(FirestoreTimestamp(now));
                            tx_db
                                .fluent()
                                .update()
                                .in_col(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                                .document_id(&actor_w)
                                .object(&tracker)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        Ok(Ok((net, actor.role)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("close private_network transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn set_linked_live_room_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        expected_prev_room_id: Option<&str>,
        new_room_id: &str,
        now: DateTime<Utc>,
    ) -> Result<PrivateNetworkDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only owner or admin may open a linked live room".into(),
                ));
            }
            if net.linked_live_room_id.as_deref() != expected_prev_room_id {
                return Err(NetworkError::Conflict {
                    code: "linked_room_conflict",
                    message: "network linked_live_room_id changed concurrently".into(),
                    details: Some(serde_json::json!({
                        "linked_live_room_id": net.linked_live_room_id,
                    })),
                });
            }
            net.linked_live_room_id = Some(new_room_id.to_string());
            net.updated_at = FirestoreTimestamp(now);
            m.networks.insert(net_id.to_string(), net.clone());
            return Ok(net);
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let prev = expected_prev_room_id.map(str::to_string);
        let new_rid = new_room_id.to_string();
        let outcome: Result<PrivateNetworkDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let prev = prev.clone();
                    let new_rid = new_rid.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only owner or admin may open a linked live room".into(),
                            )));
                        }
                        if net.linked_live_room_id != prev {
                            return Ok(Err(TxReject::Conflict {
                                code: "linked_room_conflict",
                                message: "network linked_live_room_id changed concurrently".into(),
                                details: Some(serde_json::json!({
                                    "linked_live_room_id": net.linked_live_room_id,
                                })),
                            }));
                        }
                        net.linked_live_room_id = Some(new_rid);
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(net))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("set linked_live_room_id transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_member_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        target_caip10: &str,
        new_role: Option<NetworkRole>,
        new_alias: Option<Option<String>>,
        new_capabilities: Option<Vec<String>>,
        new_notify_webhook: Option<bool>,
        now: DateTime<Utc>,
    ) -> Result<(NetworkMemberDoc, Option<String>), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let linked_room_id = net.linked_live_room_id.clone();
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(mut target) = m
                .members
                .get(&(net_id.to_string(), target_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(target.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            validate_member_update_tx(
                &actor,
                &target,
                new_role,
                new_alias.is_some(),
                new_capabilities.is_some(),
                new_notify_webhook.is_some(),
            )
            .map_err(TxReject::into_err)?;

            if let Some(nr) = new_role {
                target.role = nr;
                m.wallet_links.insert(
                    (target_caip10.to_string(), net.net_id.clone()),
                    WalletNetworkLinkDoc {
                        net_id: net.net_id.clone(),
                        name: net.name.clone(),
                        role: nr,
                        privacy_mode: net.privacy_mode,
                        joined_at: target.joined_at.clone(),
                        expires_at: net.expires_at.clone(),
                    },
                );
            }
            if let Some(alias_opt) = new_alias {
                target.alias = alias_opt;
            }
            if let Some(caps) = new_capabilities {
                target.capabilities = caps;
            }
            if let Some(notify) = new_notify_webhook {
                if notify != target.notify_webhook {
                    if notify {
                        net.notify_webhook_count = net.notify_webhook_count.saturating_add(1);
                    } else {
                        net.notify_webhook_count = net.notify_webhook_count.saturating_sub(1);
                    }
                    net.updated_at = FirestoreTimestamp(now);
                    m.networks.insert(net_id.to_string(), net);
                }
                target.notify_webhook = notify;
            }
            if actor_caip10 == target_caip10 {
                target.last_active_at = FirestoreTimestamp(now);
            }
            m.members.insert(
                (net_id.to_string(), target_caip10.to_string()),
                target.clone(),
            );
            return Ok((target, linked_room_id));
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let target_w = target_caip10.to_string();
        let outcome: Result<(NetworkMemberDoc, Option<String>), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let target_w = target_w.clone();
                    let new_alias = new_alias.clone();
                    let new_capabilities = new_capabilities.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let linked_room_id = net.linked_live_room_id.clone();
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let target_opt: Option<NetworkMemberDoc> = if actor_w == target_w {
                            Some(actor.clone())
                        } else {
                            tx_db
                                .fluent()
                                .select()
                                .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                                .parent(&net_parent)
                                .obj()
                                .one(&target_w)
                                .await
                                .map_err(backoff::Error::Permanent)?
                        };
                        let Some(mut target) = target_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(target.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if let Err(rej) = validate_member_update_tx(
                            &actor,
                            &target,
                            new_role,
                            new_alias.is_some(),
                            new_capabilities.is_some(),
                            new_notify_webhook.is_some(),
                        ) {
                            return Ok(Err(rej));
                        }

                        if let Some(nr) = new_role {
                            target.role = nr;
                            let wallet_parent = tx_db
                                .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &target_w)
                                .map_err(backoff::Error::Permanent)?;
                            let link = WalletNetworkLinkDoc {
                                net_id: net.net_id.clone(),
                                name: net.name.clone(),
                                role: nr,
                                privacy_mode: net.privacy_mode,
                                joined_at: target.joined_at.clone(),
                                expires_at: net.expires_at.clone(),
                            };
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PNET_LINKS_SUBCOLLECTION)
                                .document_id(&net.net_id)
                                .parent(&wallet_parent)
                                .object(&link)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        if let Some(alias_opt) = new_alias {
                            target.alias = alias_opt;
                        }
                        if let Some(caps) = new_capabilities {
                            target.capabilities = caps;
                        }
                        if let Some(notify) = new_notify_webhook {
                            if notify != target.notify_webhook {
                                if notify {
                                    net.notify_webhook_count =
                                        net.notify_webhook_count.saturating_add(1);
                                } else {
                                    net.notify_webhook_count =
                                        net.notify_webhook_count.saturating_sub(1);
                                }
                                net.updated_at = FirestoreTimestamp(now);
                                tx_db
                                    .fluent()
                                    .update()
                                    .in_col(PRIVATE_NETWORKS_COLLECTION)
                                    .document_id(&nid)
                                    .object(&net)
                                    .add_to_transaction(tx)
                                    .map_err(backoff::Error::Permanent)?;
                            }
                            target.notify_webhook = notify;
                        }
                        if actor_w == target_w {
                            target.last_active_at = FirestoreTimestamp(now);
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_MEMBERS_SUBCOLLECTION)
                            .document_id(&target_w)
                            .parent(&net_parent)
                            .object(&target)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((target, linked_room_id)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("update pnet_member transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    // -----------------------------------------------------------------------
    // Members & Wallet Links
    // -----------------------------------------------------------------------

    pub async fn get_member(
        &self,
        net_id: &str,
        caip10: &str,
    ) -> Result<Option<NetworkMemberDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m
                .members
                .get(&(net_id.to_string(), caip10.to_string()))
                .cloned());
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
            .parent(&parent)
            .obj()
            .one(caip10)
            .await
            .context("get pnet_member")
            .map_err(Into::into)
    }

    pub async fn list_members(
        &self,
        net_id: &str,
        limit: u32,
    ) -> Result<Vec<NetworkMemberDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .members
                .iter()
                .filter(|((nid, _), _)| nid == net_id)
                .map(|(_, v)| v.clone())
                .collect();
            out.sort_by(|a, b| a.wallet.cmp(&b.wallet));
            out.truncate(limit as usize);
            return Ok(out);
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .from(PNET_MEMBERS_SUBCOLLECTION)
            .parent(&parent)
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list pnet_members")
            .map_err(Into::into)
    }

    pub async fn save_member(
        &self,
        net_id: &str,
        member: &NetworkMemberDoc,
    ) -> Result<(), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.members
                .insert((net_id.to_string(), member.wallet.clone()), member.clone());
            return Ok(());
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .update()
            .in_col(PNET_MEMBERS_SUBCOLLECTION)
            .document_id(&member.wallet)
            .parent(&parent)
            .object(member)
            .execute::<()>()
            .await
            .context("update pnet_member")
            .map_err(Into::into)
    }

    pub async fn save_wallet_link(
        &self,
        caip10: &str,
        link: &WalletNetworkLinkDoc,
    ) -> Result<(), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.wallet_links
                .insert((caip10.to_string(), link.net_id.clone()), link.clone());
            return Ok(());
        };
        let parent = Self::wallet_parent(db, caip10)?;
        db.fluent()
            .update()
            .in_col(PNET_LINKS_SUBCOLLECTION)
            .document_id(&link.net_id)
            .parent(&parent)
            .object(link)
            .execute::<()>()
            .await
            .context("update pnet_link")
            .map_err(Into::into)
    }

    pub async fn list_wallet_links(
        &self,
        caip10: &str,
        limit: u32,
    ) -> Result<Vec<WalletNetworkLinkDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .wallet_links
                .iter()
                .filter(|((w, _), _)| w == caip10)
                .map(|(_, v)| v.clone())
                .collect();
            out.sort_by(|a, b| b.joined_at.0.cmp(&a.joined_at.0));
            out.truncate(limit as usize);
            return Ok(out);
        };
        let parent = Self::wallet_parent(db, caip10)?;
        db.fluent()
            .select()
            .from(PNET_LINKS_SUBCOLLECTION)
            .parent(&parent)
            .order_by([("joined_at", FirestoreQueryDirection::Descending)])
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list pnet_links")
            .map_err(Into::into)
    }

    pub async fn delete_wallet_link(&self, caip10: &str, net_id: &str) -> Result<(), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.wallet_links
                .remove(&(caip10.to_string(), net_id.to_string()));
            return Ok(());
        };
        let parent = Self::wallet_parent(db, caip10)?;
        let _ = db
            .fluent()
            .delete()
            .from(PNET_LINKS_SUBCOLLECTION)
            .document_id(net_id)
            .parent(&parent)
            .execute()
            .await;
        Ok(())
    }

    /// Transactionally verify that `net_id` is closed, expired, or missing and
    /// prune it from BOTH `wallet_links` and `wallet_trackers` atomically so the
    /// two projections never diverge (`ISA-MCP-4`).
    pub async fn prune_dead_wallet_link_and_tracker(
        &self,
        caip10: &str,
        net_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), NetworkError> {
        validate_firestore_doc_id(caip10)?;
        validate_firestore_doc_id(net_id)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let link_expired = m
                .wallet_links
                .get(&(caip10.to_string(), net_id.to_string()))
                .is_some_and(|l| is_expired(l.expires_at.as_ref(), now));
            let net_dead = classify_tracked_network(m.networks.get(net_id), caip10, now)
                == TrackedNetLiveness::DeadOrExpired;
            if net_dead || link_expired {
                m.wallet_links
                    .remove(&(caip10.to_string(), net_id.to_string()));
                if let Some(tracker) = m.wallet_trackers.get_mut(caip10) {
                    tracker.owned_net_ids.retain(|id| id != net_id);
                    tracker.joined_net_ids.retain(|id| id != net_id);
                    tracker.updated_at = Some(FirestoreTimestamp(now));
                }
            }
            return Ok(());
        };

        let wallet = caip10.to_string();
        let nid = net_id.to_string();
        db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
            move |tx_db, tx| {
                let wallet = wallet.clone();
                let nid = nid.clone();
                Box::pin(async move {
                    let net_opt: Option<PrivateNetworkDoc> = tx_db
                        .fluent()
                        .select()
                        .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                        .obj()
                        .one(&nid)
                        .await
                        .map_err(backoff::Error::Permanent)?;
                    if classify_tracked_network(net_opt.as_ref(), &wallet, now)
                        != TrackedNetLiveness::DeadOrExpired
                    {
                        return Ok(());
                    }
                    let tracker_opt: Option<WalletMembershipTrackerDoc> = tx_db
                        .fluent()
                        .select()
                        .by_id_in(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                        .obj()
                        .one(&wallet)
                        .await
                        .map_err(backoff::Error::Permanent)?;
                    let wallet_parent = tx_db
                        .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &wallet)
                        .map_err(backoff::Error::Permanent)?;
                    tx_db
                        .fluent()
                        .delete()
                        .from(PNET_LINKS_SUBCOLLECTION)
                        .document_id(&nid)
                        .parent(&wallet_parent)
                        .add_to_transaction(tx)
                        .map_err(backoff::Error::Permanent)?;
                    if let Some(mut tracker) = tracker_opt {
                        tracker.owned_net_ids.retain(|id| id != &nid);
                        tracker.joined_net_ids.retain(|id| id != &nid);
                        tracker.updated_at = Some(FirestoreTimestamp(now));
                        tx_db
                            .fluent()
                            .update()
                            .in_col(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .document_id(&wallet)
                            .object(&tracker)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                    }
                    Ok(())
                })
            },
            firestore::FirestoreTransactionOptions::new()
                .with_max_elapsed_time(Duration::seconds(10)),
        )
        .await
        .context("prune dead wallet link and tracker transaction")?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Invites & Transactional Redemption / Revocation
    // -----------------------------------------------------------------------

    pub async fn insert_invite(&self, inv: &InviteDoc) -> Result<(), NetworkError> {
        validate_firestore_doc_id(&inv.token_hash)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.invites.insert(inv.token_hash.clone(), inv.clone());
            return Ok(());
        };
        db.fluent()
            .insert()
            .into(PNET_INVITES_COLLECTION)
            .document_id(&inv.token_hash)
            .object(inv)
            .execute::<()>()
            .await
            .context("insert pnet_invite")
            .map_err(Into::into)
    }

    /// Atomically verify active admin membership, role hierarchy, `!net.closed`,
    /// and the active invite cap inside a Firestore transaction (or in-memory
    /// mutex) before persisting a new invite (`PN-2`). Prevents a concurrently
    /// kicked admin from minting a post-kick invite and prevents race-condition
    /// invite-cap bypasses.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_invite_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        inv: &InviteDoc,
        reconcile_hint: Option<(DateTime<Utc>, u64)>,
        now: DateTime<Utc>,
    ) -> Result<InviteDoc, NetworkError> {
        validate_firestore_doc_id(net_id)?;
        validate_firestore_doc_id(actor_caip10)?;
        validate_firestore_doc_id(&inv.token_hash)?;

        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only owner or admin may create invites".into(),
                ));
            }
            if inv.role == NetworkRole::Owner || inv.role >= actor.role {
                return Err(NetworkError::ForbiddenRole(
                    "cannot mint an invite with role equal to or higher than caller's role".into(),
                ));
            }
            if let Some((observed_updated_at, reconciled_live)) = reconcile_hint {
                if net.updated_at.0 == observed_updated_at {
                    net.active_invite_count = reconciled_live;
                }
            }
            let max_active =
                limits::tier_quotas(net.owner_tier).max_active_invites_per_network as u64;
            if net.active_invite_count >= max_active {
                return Err(NetworkError::QuotaExceeded {
                    code: "max_active_invites_reached",
                    message: format!("network reached max active invites ({max_active})"),
                    retry_after_secs: None,
                });
            }
            net.active_invite_count = net.active_invite_count.saturating_add(1);
            net.updated_at = FirestoreTimestamp(now);
            let mut inv_to_store = inv.clone();
            inv_to_store.created_membership_rev = net.membership_rev;
            m.networks.insert(net_id.to_string(), net);
            m.invites
                .insert(inv_to_store.token_hash.clone(), inv_to_store.clone());
            return Ok(inv_to_store);
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let inv_owned = inv.clone();
        let outcome: Result<InviteDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let inv_owned = inv_owned.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only owner or admin may create invites".into(),
                            )));
                        }
                        if inv_owned.role == NetworkRole::Owner || inv_owned.role >= actor.role {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "cannot mint an invite with role equal to or higher than caller's role"
                                    .into(),
                            )));
                        }
                        if let Some((observed_updated_at, reconciled_live)) = reconcile_hint {
                            if net.updated_at.0 == observed_updated_at {
                                net.active_invite_count = reconciled_live;
                            }
                        }
                        let max_active =
                            limits::tier_quotas(net.owner_tier).max_active_invites_per_network
                                as u64;
                        if net.active_invite_count >= max_active {
                            return Ok(Err(TxReject::QuotaExceeded {
                                code: "max_active_invites_reached",
                                message: format!(
                                    "network reached max active invites ({max_active})"
                                ),
                            }));
                        }
                        net.active_invite_count = net.active_invite_count.saturating_add(1);
                        net.updated_at = FirestoreTimestamp(now);
                        let mut inv_owned = inv_owned;
                        inv_owned.created_membership_rev = net.membership_rev;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_INVITES_COLLECTION)
                            .document_id(&inv_owned.token_hash)
                            .object(&inv_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(inv_owned))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("create pnet invite transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn revoke_invite_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<InviteDoc, NetworkError> {
        validate_firestore_doc_id(net_id)?;
        validate_firestore_doc_id(actor_caip10)?;
        validate_firestore_doc_id(token_hash)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only owner or admin may revoke invites".into(),
                ));
            }
            let Some(mut inv) = m.invites.get(token_hash).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if inv.net_id != net_id {
                return Err(NetworkError::NotFound);
            }
            m.invites.remove(token_hash);
            net.active_invite_count = net.active_invite_count.saturating_sub(1);
            net.updated_at = FirestoreTimestamp(now);
            m.networks.insert(net_id.to_string(), net);
            inv.revoked = true;
            return Ok(inv);
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let th = token_hash.to_string();
        let outcome: Result<InviteDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let th = th.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only owner or admin may revoke invites".into(),
                            )));
                        }
                        let inv_opt: Option<InviteDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_INVITES_COLLECTION)
                            .obj()
                            .one(&th)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut inv) = inv_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if inv.net_id != nid {
                            return Ok(Err(TxReject::NotFound));
                        }
                        net.active_invite_count = net.active_invite_count.saturating_sub(1);
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .delete()
                            .from(PNET_INVITES_COLLECTION)
                            .document_id(&th)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        inv.revoked = true;
                        Ok(Ok(inv))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("revoke pnet invite transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn get_invite(&self, token_hash: &str) -> Result<Option<InviteDoc>, NetworkError> {
        validate_firestore_doc_id(token_hash)?;
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.invites.get(token_hash).cloned());
        };
        db.fluent()
            .select()
            .by_id_in(PNET_INVITES_COLLECTION)
            .obj()
            .one(token_hash)
            .await
            .context("get pnet_invite")
            .map_err(Into::into)
    }

    pub async fn save_invite(&self, inv: &InviteDoc) -> Result<(), NetworkError> {
        validate_firestore_doc_id(&inv.token_hash)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.invites.insert(inv.token_hash.clone(), inv.clone());
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(PNET_INVITES_COLLECTION)
            .document_id(&inv.token_hash)
            .object(inv)
            .execute::<()>()
            .await
            .context("update pnet_invite")
            .map_err(Into::into)
    }

    pub async fn delete_invite(&self, token_hash: &str) -> Result<(), NetworkError> {
        validate_firestore_doc_id(token_hash)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.invites.remove(token_hash);
            return Ok(());
        };
        db.fluent()
            .delete()
            .from(PNET_INVITES_COLLECTION)
            .document_id(token_hash)
            .execute()
            .await
            .context("delete pnet_invite")
            .map_err(Into::into)
    }

    pub async fn list_invites_for_network(
        &self,
        net_id: &str,
        limit: u32,
    ) -> Result<Vec<InviteDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .invites
                .values()
                .filter(|i| i.net_id == net_id)
                .cloned()
                .collect();
            out.sort_by(|a, b| b.created_at.0.cmp(&a.created_at.0));
            out.truncate(limit as usize);
            return Ok(out);
        };
        db.fluent()
            .select()
            .from(PNET_INVITES_COLLECTION)
            .filter(|q| q.field("net_id").eq(net_id))
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list invites for network")
            .map_err(Into::into)
    }

    pub async fn list_invites_for_target_wallet(
        &self,
        caip10: &str,
        limit: u32,
    ) -> Result<Vec<InviteDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .invites
                .values()
                .filter(|i| i.target_wallet.as_deref() == Some(caip10))
                .cloned()
                .collect();
            out.sort_by(|a, b| b.created_at.0.cmp(&a.created_at.0));
            out.truncate(limit as usize);
            return Ok(out);
        };
        db.fluent()
            .select()
            .from(PNET_INVITES_COLLECTION)
            .filter(|q| q.field("target_wallet").eq(caip10))
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list target wallet invites")
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn redeem_invite_atomic(
        &self,
        token_hash: &str,
        caller_caip10: &str,
        caller_tier: crate::inbox::SenderTier,
        caller_eigentrust_score: f64,
        alias: Option<String>,
        capabilities: Vec<String>,
        max_joined_for_caller: usize,
        pre_scanned_joined_ids: &[String],
        stale_link_ids: &[String],
        now: DateTime<Utc>,
    ) -> Result<(PrivateNetworkDoc, NetworkMemberDoc), NetworkError> {
        validate_firestore_doc_id(token_hash)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut inv) = m.invites.get(token_hash).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if inv.revoked || inv.expires_at.0 <= now || inv.uses >= inv.max_uses {
                return Err(NetworkError::NotFound);
            }
            if let Some(ref target) = inv.target_wallet {
                if target != caller_caip10 {
                    return Err(NetworkError::NotFound);
                }
            }
            let Some(mut net) = m.networks.get(&inv.net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !invite_allowed_for_network_and_caller(&net, &inv, caller_caip10) {
                return Err(NetworkError::NotFound);
            }
            let req_tier = MinAdmissionTier::strictest(net.min_tier, inv.min_tier);
            if !req_tier.satisfied_by(caller_tier) {
                return Err(NetworkError::ForbiddenRole(format!(
                    "network admission requires tier `{req_tier:?}`"
                )));
            }
            let req_score = match (net.min_eigentrust, inv.min_eigentrust) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
            if let Some(min_score) = req_score {
                if caller_eigentrust_score < min_score {
                    return Err(NetworkError::ForbiddenRole(format!(
                        "network admission requires EigenTrust score >= {min_score:.6}"
                    )));
                }
            }
            if let Some(existing) = m
                .members
                .get(&(net.net_id.clone(), caller_caip10.to_string()))
            {
                return Ok((net, existing.clone()));
            }
            let stale_set: std::collections::HashSet<&str> =
                stale_link_ids.iter().map(String::as_str).collect();
            let mut candidate_ids: std::collections::BTreeSet<String> = pre_scanned_joined_ids
                .iter()
                .filter(|id| !stale_set.contains(id.as_str()))
                .cloned()
                .collect();
            for (w, nid) in m.wallet_links.keys() {
                if w == caller_caip10 && !stale_set.contains(nid.as_str()) {
                    candidate_ids.insert(nid.clone());
                }
            }
            if let Some(tracker) = m.wallet_trackers.get(caller_caip10).cloned() {
                for id in tracker
                    .owned_net_ids
                    .into_iter()
                    .chain(tracker.joined_net_ids)
                {
                    if !stale_set.contains(id.as_str()) {
                        candidate_ids.insert(id);
                    }
                }
            }
            // Transactionally verify liveness of every tracked/scanned net ID against
            // `networks` and prune closed/expired/missing entries (`ISA-MCP-4`).
            let mut owned_set: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            let mut merged_joined: std::collections::BTreeSet<String> =
                std::collections::BTreeSet::new();
            let mut dead_ids: Vec<String> = stale_link_ids.to_vec();
            for id in candidate_ids {
                match classify_tracked_network(m.networks.get(&id), caller_caip10, now) {
                    TrackedNetLiveness::ActiveOwned => {
                        owned_set.insert(id.clone());
                        merged_joined.insert(id);
                    }
                    TrackedNetLiveness::ActiveJoined => {
                        merged_joined.insert(id);
                    }
                    TrackedNetLiveness::DeadOrExpired => {
                        dead_ids.push(id);
                    }
                }
            }
            for dead_nid in &dead_ids {
                m.wallet_links
                    .remove(&(caller_caip10.to_string(), dead_nid.clone()));
            }
            if merged_joined.len() >= max_joined_for_caller {
                return Err(NetworkError::QuotaExceeded {
                    code: "network_join_limit_reached",
                    message: format!(
                        "wallet has reached its active joined network cap ({max_joined_for_caller})"
                    ),
                    retry_after_secs: None,
                });
            }
            if net.member_count >= u64::from(net.max_members) {
                return Err(NetworkError::Conflict {
                    code: "network_full",
                    message: format!("network has reached max_members ({})", net.max_members),
                    details: None,
                });
            }
            let role = if inv.role == NetworkRole::Owner {
                NetworkRole::Member
            } else {
                inv.role
            };
            inv.uses = inv.uses.saturating_add(1);
            net.member_count = net.member_count.saturating_add(1);
            net.updated_at = FirestoreTimestamp(now);
            let member = NetworkMemberDoc {
                wallet: caller_caip10.to_string(),
                role,
                alias,
                capabilities,
                notify_webhook: false,
                joined_at: FirestoreTimestamp(now),
                last_active_at: FirestoreTimestamp(now),
                expires_at: net.expires_at.clone(),
            };
            let link = WalletNetworkLinkDoc {
                net_id: net.net_id.clone(),
                name: net.name.clone(),
                role,
                privacy_mode: net.privacy_mode,
                joined_at: FirestoreTimestamp(now),
                expires_at: net.expires_at.clone(),
            };
            if inv.uses >= inv.max_uses {
                m.invites.remove(token_hash);
                net.active_invite_count = net.active_invite_count.saturating_sub(1);
            } else {
                m.invites.insert(token_hash.to_string(), inv);
            }
            merged_joined.insert(net.net_id.clone());
            m.wallet_trackers.insert(
                caller_caip10.to_string(),
                WalletMembershipTrackerDoc {
                    owned_net_ids: owned_set.into_iter().collect(),
                    joined_net_ids: merged_joined.into_iter().collect(),
                    updated_at: Some(FirestoreTimestamp(now)),
                },
            );
            m.networks.insert(net.net_id.clone(), net.clone());
            m.members.insert(
                (net.net_id.clone(), caller_caip10.to_string()),
                member.clone(),
            );
            m.wallet_links
                .insert((caller_caip10.to_string(), net.net_id.clone()), link);
            return Ok((net, member));
        };

        let th = token_hash.to_string();
        let caller = caller_caip10.to_string();
        let pre_joined = pre_scanned_joined_ids.to_vec();
        let stale_ids = stale_link_ids.to_vec();
        let outcome: Result<(PrivateNetworkDoc, NetworkMemberDoc), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let th = th.clone();
                    let caller = caller.clone();
                    let alias = alias.clone();
                    let capabilities = capabilities.clone();
                    let pre_joined = pre_joined.clone();
                    let stale_ids = stale_ids.clone();
                    Box::pin(async move {
                        let inv_opt: Option<InviteDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_INVITES_COLLECTION)
                            .obj()
                            .one(&th)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut inv) = inv_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if inv.revoked || inv.expires_at.0 <= now || inv.uses >= inv.max_uses {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if let Some(ref target) = inv.target_wallet {
                            if target != &caller {
                                return Ok(Err(TxReject::NotFound));
                            }
                        }
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&inv.net_id)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !invite_allowed_for_network_and_caller(&net, &inv, &caller) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let req_tier = MinAdmissionTier::strictest(net.min_tier, inv.min_tier);
                        if !req_tier.satisfied_by(caller_tier) {
                            return Ok(Err(TxReject::ForbiddenRole(format!(
                                "network admission requires tier `{req_tier:?}`"
                            ))));
                        }
                        let req_score = match (net.min_eigentrust, inv.min_eigentrust) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (Some(a), None) | (None, Some(a)) => Some(a),
                            (None, None) => None,
                        };
                        if let Some(min_score) = req_score {
                            if caller_eigentrust_score < min_score {
                                return Ok(Err(TxReject::ForbiddenRole(format!(
                                    "network admission requires EigenTrust score >= {min_score:.6}"
                                ))));
                            }
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &net.net_id)
                            .map_err(backoff::Error::Permanent)?;
                        let existing: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&caller)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        if let Some(existing_member) = existing {
                            return Ok(Ok((net, existing_member)));
                        }
                        let wallet_parent = tx_db
                            .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &caller)
                            .map_err(backoff::Error::Permanent)?;
                        let tracker_opt: Option<WalletMembershipTrackerDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .obj()
                            .one(&caller)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let stale_set: std::collections::HashSet<&str> =
                            stale_ids.iter().map(String::as_str).collect();
                        let mut candidate_ids: std::collections::BTreeSet<String> = pre_joined
                            .into_iter()
                            .filter(|id| !stale_set.contains(id.as_str()))
                            .collect();
                        if let Some(tracker) = tracker_opt {
                            for id in tracker
                                .owned_net_ids
                                .into_iter()
                                .chain(tracker.joined_net_ids)
                            {
                                if !stale_set.contains(id.as_str()) {
                                    candidate_ids.insert(id);
                                }
                            }
                        }
                        // Transactionally verify liveness of every tracked/scanned net ID
                        // against `PRIVATE_NETWORKS_COLLECTION` before enforcing join cap (`ISA-MCP-4`).
                        let mut owned_set: std::collections::BTreeSet<String> =
                            std::collections::BTreeSet::new();
                        let mut merged_joined: std::collections::BTreeSet<String> =
                            std::collections::BTreeSet::new();
                        let mut dead_ids: Vec<String> = stale_ids.clone();
                        for id in candidate_ids {
                            let existing_net: Option<PrivateNetworkDoc> = if id == net.net_id {
                                Some(net.clone())
                            } else {
                                tx_db
                                    .fluent()
                                    .select()
                                    .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                                    .obj()
                                    .one(&id)
                                    .await
                                    .map_err(backoff::Error::Permanent)?
                            };
                            match classify_tracked_network(existing_net.as_ref(), &caller, now) {
                                TrackedNetLiveness::ActiveOwned => {
                                    owned_set.insert(id.clone());
                                    merged_joined.insert(id);
                                }
                                TrackedNetLiveness::ActiveJoined => {
                                    merged_joined.insert(id);
                                }
                                TrackedNetLiveness::DeadOrExpired => {
                                    dead_ids.push(id);
                                }
                            }
                        }
                        if merged_joined.len() >= max_joined_for_caller {
                            return Ok(Err(TxReject::QuotaExceeded {
                                code: "network_join_limit_reached",
                                message: format!(
                                    "wallet has reached its active joined network cap ({max_joined_for_caller})"
                                ),
                            }));
                        }
                        if net.member_count >= u64::from(net.max_members) {
                            return Ok(Err(TxReject::Conflict {
                                code: "network_full",
                                message: format!(
                                    "network has reached max_members ({})",
                                    net.max_members
                                ),
                                details: None,
                            }));
                        }
                        let role = if inv.role == NetworkRole::Owner {
                            NetworkRole::Member
                        } else {
                            inv.role
                        };
                        inv.uses = inv.uses.saturating_add(1);
                        net.member_count = net.member_count.saturating_add(1);
                        net.updated_at = FirestoreTimestamp(now);
                        let member = NetworkMemberDoc {
                            wallet: caller.clone(),
                            role,
                            alias,
                            capabilities,
                            notify_webhook: false,
                            joined_at: FirestoreTimestamp(now),
                            last_active_at: FirestoreTimestamp(now),
                            expires_at: net.expires_at.clone(),
                        };
                        let link = WalletNetworkLinkDoc {
                            net_id: net.net_id.clone(),
                            name: net.name.clone(),
                            role,
                            privacy_mode: net.privacy_mode,
                            joined_at: FirestoreTimestamp(now),
                            expires_at: net.expires_at.clone(),
                        };
                        merged_joined.insert(net.net_id.clone());
                        let next_tracker = WalletMembershipTrackerDoc {
                            owned_net_ids: owned_set.into_iter().collect(),
                            joined_net_ids: merged_joined.into_iter().collect(),
                            updated_at: Some(FirestoreTimestamp(now)),
                        };
                        for dead_id in &dead_ids {
                            if dead_id != &net.net_id {
                                tx_db
                                    .fluent()
                                    .delete()
                                    .from(PNET_LINKS_SUBCOLLECTION)
                                    .document_id(dead_id)
                                    .parent(&wallet_parent)
                                    .add_to_transaction(tx)
                                    .map_err(backoff::Error::Permanent)?;
                            }
                        }
                        if inv.uses >= inv.max_uses {
                            net.active_invite_count = net.active_invite_count.saturating_sub(1);
                            tx_db
                                .fluent()
                                .delete()
                                .from(PNET_INVITES_COLLECTION)
                                .document_id(&th)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        } else {
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PNET_INVITES_COLLECTION)
                                .document_id(&th)
                                .object(&inv)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .document_id(&caller)
                            .object(&next_tracker)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&net.net_id)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_MEMBERS_SUBCOLLECTION)
                            .document_id(&caller)
                            .parent(&net_parent)
                            .object(&member)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_LINKS_SUBCOLLECTION)
                            .document_id(&net.net_id)
                            .parent(&wallet_parent)
                            .object(&link)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((net, member)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("redeem pnet invite transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn remove_member_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        target_caip10: &str,
        now: DateTime<Utc>,
    ) -> Result<PrivateNetworkDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(target) = m
                .members
                .get(&(net_id.to_string(), target_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(target.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if actor_caip10 == target_caip10 {
                if target.role == NetworkRole::Owner {
                    return Err(NetworkError::BadRequest(
                        "network owner cannot leave without closing the network".into(),
                    ));
                }
            } else if !actor.role.can_manage_target(target.role) {
                return Err(NetworkError::ForbiddenRole(
                    "caller role cannot remove target member".into(),
                ));
            }
            m.members
                .remove(&(net_id.to_string(), target_caip10.to_string()));
            m.wallet_links
                .remove(&(target_caip10.to_string(), net_id.to_string()));
            if let Some(tracker) = m.wallet_trackers.get_mut(target_caip10) {
                tracker.joined_net_ids.retain(|id| id != net_id);
                tracker.owned_net_ids.retain(|id| id != net_id);
                tracker.updated_at = Some(FirestoreTimestamp(now));
            }
            net.member_count = net.member_count.saturating_sub(1);
            net.membership_rev = net.membership_rev.saturating_add(1);
            let rev = net.membership_rev;
            record_removed_wallet(&mut net, target_caip10.to_string(), rev);
            if target.notify_webhook {
                net.notify_webhook_count = net.notify_webhook_count.saturating_sub(1);
            }
            net.updated_at = FirestoreTimestamp(now);
            if net.privacy_mode == PrivacyMode::E2eeV1 {
                net.min_write_epoch = net.key_epoch.saturating_add(1).max(net.min_write_epoch);
                net.rotation_required = true;
            }
            m.networks.insert(net_id.to_string(), net.clone());
            return Ok(net);
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let target_w = target_caip10.to_string();
        let outcome: Result<PrivateNetworkDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let target_w = target_w.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let target_opt: Option<NetworkMemberDoc> = if actor_w == target_w {
                            Some(actor.clone())
                        } else {
                            tx_db
                                .fluent()
                                .select()
                                .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                                .parent(&net_parent)
                                .obj()
                                .one(&target_w)
                                .await
                                .map_err(backoff::Error::Permanent)?
                        };
                        let Some(target) = target_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(target.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if actor_w == target_w {
                            if target.role == NetworkRole::Owner {
                                return Ok(Err(TxReject::BadRequest(
                                    "network owner cannot leave without closing the network".into(),
                                )));
                            }
                        } else if !actor.role.can_manage_target(target.role) {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "caller role cannot remove target member".into(),
                            )));
                        }
                        let wallet_parent = tx_db
                            .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &target_w)
                            .map_err(backoff::Error::Permanent)?;
                        let tracker_opt: Option<WalletMembershipTrackerDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                            .obj()
                            .one(&target_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        net.member_count = net.member_count.saturating_sub(1);
                        net.membership_rev = net.membership_rev.saturating_add(1);
                        let rev = net.membership_rev;
                        record_removed_wallet(&mut net, target_w.clone(), rev);
                        if target.notify_webhook {
                            net.notify_webhook_count = net.notify_webhook_count.saturating_sub(1);
                        }
                        net.updated_at = FirestoreTimestamp(now);
                        if net.privacy_mode == PrivacyMode::E2eeV1 {
                            net.min_write_epoch =
                                net.key_epoch.saturating_add(1).max(net.min_write_epoch);
                            net.rotation_required = true;
                        }
                        tx_db
                            .fluent()
                            .delete()
                            .from(PNET_MEMBERS_SUBCOLLECTION)
                            .document_id(&target_w)
                            .parent(&net_parent)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .delete()
                            .from(PNET_LINKS_SUBCOLLECTION)
                            .document_id(&nid)
                            .parent(&wallet_parent)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        if let Some(mut tracker) = tracker_opt {
                            tracker.owned_net_ids.retain(|id| id != &nid);
                            tracker.joined_net_ids.retain(|id| id != &nid);
                            tracker.updated_at = Some(FirestoreTimestamp(now));
                            tx_db
                                .fluent()
                                .update()
                                .in_col(WALLET_PNET_MEMBERSHIPS_COLLECTION)
                                .document_id(&target_w)
                                .object(&tracker)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(net))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("remove pnet member transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    // -----------------------------------------------------------------------
    // Channels & Entries
    // -----------------------------------------------------------------------

    pub async fn get_channel(
        &self,
        net_id: &str,
        slug: &str,
    ) -> Result<Option<NetworkChannelDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m
                .channels
                .get(&(net_id.to_string(), slug.to_string()))
                .cloned());
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .by_id_in(PNET_CHANNELS_SUBCOLLECTION)
            .parent(&parent)
            .obj()
            .one(slug)
            .await
            .context("get pnet_channel")
            .map_err(Into::into)
    }

    pub async fn list_channels(
        &self,
        net_id: &str,
        limit: u32,
    ) -> Result<Vec<NetworkChannelDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .channels
                .iter()
                .filter(|((nid, _), _)| nid == net_id)
                .map(|(_, v)| v.clone())
                .collect();
            out.sort_by(|a, b| a.slug.cmp(&b.slug));
            out.truncate(limit as usize);
            return Ok(out);
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .from(PNET_CHANNELS_SUBCOLLECTION)
            .parent(&parent)
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list pnet_channels")
            .map_err(Into::into)
    }

    pub async fn create_channel_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        channel: &NetworkChannelDoc,
        now: DateTime<Utc>,
    ) -> Result<NetworkChannelDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only owner or admin may create channels".into(),
                ));
            }
            if m.channels
                .contains_key(&(net_id.to_string(), channel.slug.clone()))
            {
                return Err(NetworkError::Conflict {
                    code: "channel_exists",
                    message: format!("channel `{}` already exists", channel.slug),
                    details: None,
                });
            }
            if net.channel_count >= u64::from(net.max_channels) {
                return Err(NetworkError::QuotaExceeded {
                    code: "channel_limit_reached",
                    message: format!("network reached max_channels ({})", net.max_channels),
                    retry_after_secs: None,
                });
            }
            net.channel_count = net.channel_count.saturating_add(1);
            net.updated_at = FirestoreTimestamp(now);
            m.networks.insert(net_id.to_string(), net);
            m.channels
                .insert((net_id.to_string(), channel.slug.clone()), channel.clone());
            return Ok(channel.clone());
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let ch = channel.clone();
        let outcome: Result<NetworkChannelDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let ch = ch.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only owner or admin may create channels".into(),
                            )));
                        }
                        let existing: Option<NetworkChannelDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_CHANNELS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&ch.slug)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        if existing.is_some() {
                            return Ok(Err(TxReject::Conflict {
                                code: "channel_exists",
                                message: format!("channel `{}` already exists", ch.slug),
                                details: None,
                            }));
                        }
                        if net.channel_count >= u64::from(net.max_channels) {
                            return Ok(Err(TxReject::QuotaExceeded {
                                code: "channel_limit_reached",
                                message: format!(
                                    "network reached max_channels ({})",
                                    net.max_channels
                                ),
                            }));
                        }
                        net.channel_count = net.channel_count.saturating_add(1);
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_CHANNELS_SUBCOLLECTION)
                            .document_id(&ch.slug)
                            .parent(&net_parent)
                            .object(&ch)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(ch))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("create pnet channel transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn find_entry_by_delivery_key(
        &self,
        net_id: &str,
        channel: &str,
        delivery_hash: &str,
    ) -> Result<Option<NetworkEntryDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(entry_id) = m.deliveries.get(delivery_hash) else {
                return Ok(None);
            };
            return Ok(m
                .entries
                .get(&(net_id.to_string(), channel.to_string(), entry_id.clone()))
                .cloned());
        };
        let parent = Self::chan_parent(db, net_id, channel)?;
        let found: Vec<NetworkEntryDoc> = db
            .fluent()
            .select()
            .from(PNET_ENTRIES_SUBCOLLECTION)
            .parent(&parent)
            .filter(|q| q.field("delivery_key_hash").eq(delivery_hash))
            .limit(1)
            .obj()
            .query()
            .await
            .context("lookup pnet entry by delivery_key")?;
        Ok(found.into_iter().next())
    }

    pub async fn insert_entry_and_bump_channel(
        &self,
        entry: &NetworkEntryDoc,
        now: DateTime<Utc>,
    ) -> Result<NetworkChannelDoc, NetworkError> {
        validate_firestore_doc_id(&entry.entry_id)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(net) = m.networks.get(&entry.net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(entry.net_id.clone(), entry.author_wallet.clone()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(mut ch) = m
                .channels
                .get(&(entry.net_id.clone(), entry.channel.clone()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if !actor.role.can_write_content() || actor.role < ch.min_write_role {
                return Err(NetworkError::ForbiddenRole(
                    "caller role cannot post in this channel".into(),
                ));
            }
            if net.privacy_mode == PrivacyMode::E2eeV1 {
                let valid_epoch = !net.rotation_required
                    && net.key_epoch >= net.min_write_epoch
                    && entry.ciphertext_v1.as_ref().is_some_and(|e| {
                        e.epoch == net.key_epoch && e.epoch >= net.min_write_epoch
                    });
                if !valid_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        &net.net_id,
                        net.key_epoch.max(net.min_write_epoch),
                    ));
                }
            }
            let next_head = match ch.latest_entry_id.as_deref() {
                Some(cur) if cur >= entry.entry_id.as_str() => cur.to_string(),
                _ => entry.entry_id.clone(),
            };
            ch.latest_entry_id = Some(next_head);
            if entry.target_wallets.is_none() {
                let next_pub_head = match ch.latest_public_entry_id.as_deref() {
                    Some(cur) if cur >= entry.entry_id.as_str() => cur.to_string(),
                    _ => entry.entry_id.clone(),
                };
                ch.latest_public_entry_id = Some(next_pub_head);
            }
            ch.entry_count = ch.entry_count.saturating_add(1);
            ch.updated_at = FirestoreTimestamp(now);
            m.entries.insert(
                (
                    entry.net_id.clone(),
                    entry.channel.clone(),
                    entry.entry_id.clone(),
                ),
                entry.clone(),
            );
            if let Some(ref dh) = entry.delivery_key_hash {
                m.deliveries.insert(dh.clone(), entry.entry_id.clone());
            }
            m.channels
                .insert((entry.net_id.clone(), ch.slug.clone()), ch.clone());
            return Ok(ch);
        };

        let entry_owned = entry.clone();
        let outcome: Result<NetworkChannelDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let entry_owned = entry_owned.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&entry_owned.net_id)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &entry_owned.net_id)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&entry_owned.author_wallet)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let ch_opt: Option<NetworkChannelDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_CHANNELS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&entry_owned.channel)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut ch) = ch_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if !actor.role.can_write_content() || actor.role < ch.min_write_role {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "caller role cannot post in this channel".into(),
                            )));
                        }
                        if net.privacy_mode == PrivacyMode::E2eeV1 {
                            let valid_epoch = !net.rotation_required
                                && net.key_epoch >= net.min_write_epoch
                                && entry_owned.ciphertext_v1.as_ref().is_some_and(|e| {
                                    e.epoch == net.key_epoch && e.epoch >= net.min_write_epoch
                                });
                            if !valid_epoch {
                                let min_req = net.key_epoch.max(net.min_write_epoch);
                                return Ok(Err(TxReject::Conflict {
                                    code: "epoch_rotation_required",
                                    message: format!(
                                        "network `{}` requires an owner/admin to publish signed epoch >= {min_req} before new e2ee_v1 writes are accepted",
                                        net.net_id
                                    ),
                                    details: Some(serde_json::json!({
                                        "net_id": net.net_id,
                                        "min_write_epoch": min_req,
                                    })),
                                }));
                            }
                        }
                        let next_head = match ch.latest_entry_id.as_deref() {
                            Some(cur) if cur >= entry_owned.entry_id.as_str() => cur.to_string(),
                            _ => entry_owned.entry_id.clone(),
                        };
                        ch.latest_entry_id = Some(next_head);
                        if entry_owned.target_wallets.is_none() {
                            let next_pub_head = match ch.latest_public_entry_id.as_deref() {
                                Some(cur) if cur >= entry_owned.entry_id.as_str() => {
                                    cur.to_string()
                                }
                                _ => entry_owned.entry_id.clone(),
                            };
                            ch.latest_public_entry_id = Some(next_pub_head);
                        }
                        ch.entry_count = ch.entry_count.saturating_add(1);
                        ch.updated_at = FirestoreTimestamp(now);
                        let chan_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &entry_owned.net_id)
                            .map_err(backoff::Error::Permanent)?
                            .at(PNET_CHANNELS_SUBCOLLECTION, &entry_owned.channel)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_ENTRIES_SUBCOLLECTION)
                            .document_id(&entry_owned.entry_id)
                            .parent(&chan_parent)
                            .object(&entry_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_CHANNELS_SUBCOLLECTION)
                            .document_id(&ch.slug)
                            .parent(&net_parent)
                            .object(&ch)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(ch))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("insert pnet_entry and bump channel transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn list_entries(
        &self,
        net_id: &str,
        channel: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<NetworkEntryDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .entries
                .iter()
                .filter(|((nid, ch, _), _)| nid == net_id && ch == channel)
                .map(|(_, v)| v.clone())
                .filter(|e| match after {
                    Some(a) => e.entry_id.as_str() > a,
                    None => true,
                })
                .collect();
            if after.is_some() {
                out.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
            } else {
                out.sort_by(|a, b| b.entry_id.cmp(&a.entry_id));
            }
            out.truncate(limit as usize);
            return Ok(out);
        };
        let chan_parent = Self::chan_parent(db, net_id, channel)?;
        if let Some(cursor) = after {
            db.fluent()
                .select()
                .from(PNET_ENTRIES_SUBCOLLECTION)
                .parent(&chan_parent)
                .filter(|q| q.field("entry_id").greater_than(cursor))
                .order_by([("entry_id", FirestoreQueryDirection::Ascending)])
                .limit(limit)
                .obj()
                .query()
                .await
                .context("list pnet_entries after cursor")
                .map_err(Into::into)
        } else {
            db.fluent()
                .select()
                .from(PNET_ENTRIES_SUBCOLLECTION)
                .parent(&chan_parent)
                .order_by([("entry_id", FirestoreQueryDirection::Descending)])
                .limit(limit)
                .obj()
                .query()
                .await
                .context("list latest pnet_entries")
                .map_err(Into::into)
        }
    }

    pub async fn list_entries_before(
        &self,
        net_id: &str,
        channel: &str,
        before: &str,
        limit: u32,
    ) -> Result<Vec<NetworkEntryDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> = m
                .entries
                .iter()
                .filter(|((nid, ch, _), _)| nid == net_id && ch == channel)
                .map(|(_, v)| v.clone())
                .filter(|e| e.entry_id.as_str() < before)
                .collect();
            out.sort_by(|a, b| b.entry_id.cmp(&a.entry_id));
            out.truncate(limit as usize);
            return Ok(out);
        };
        let chan_parent = Self::chan_parent(db, net_id, channel)?;
        db.fluent()
            .select()
            .from(PNET_ENTRIES_SUBCOLLECTION)
            .parent(&chan_parent)
            .filter(|q| q.field("entry_id").less_than(before))
            .order_by([("entry_id", FirestoreQueryDirection::Descending)])
            .limit(limit)
            .obj()
            .query()
            .await
            .context("list pnet_entries before cursor")
            .map_err(Into::into)
    }

    // -----------------------------------------------------------------------
    // Shared CAS KV Memory
    // -----------------------------------------------------------------------

    pub async fn get_kv(
        &self,
        net_id: &str,
        key: &str,
    ) -> Result<Option<NetworkKvDoc>, NetworkError> {
        let doc_id = kv_doc_id(key);
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.kv.get(&(net_id.to_string(), doc_id)).cloned());
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .by_id_in(PNET_KV_SUBCOLLECTION)
            .parent(&parent)
            .obj()
            .one(&doc_id)
            .await
            .context("get pnet_kv")
            .map_err(Into::into)
    }

    pub async fn list_kv(
        &self,
        net_id: &str,
        prefix: Option<&str>,
        limit: u32,
    ) -> Result<Vec<NetworkKvDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut out: Vec<_> =
                m.kv.iter()
                    .filter(|((nid, _), _)| nid == net_id)
                    .map(|(_, v)| v.clone())
                    .filter(|d| match prefix {
                        Some(p) => d.key.starts_with(p),
                        None => true,
                    })
                    .collect();
            if prefix.is_some() {
                out.sort_by(|a, b| a.key.cmp(&b.key));
            } else {
                out.sort_by(|a, b| b.updated_at.0.cmp(&a.updated_at.0));
            }
            out.truncate(limit as usize);
            return Ok(out);
        };
        let parent = Self::net_parent(db, net_id)?;
        if let Some(p) = prefix.filter(|s| !s.is_empty()) {
            let hi = prefix_upper_bound(p);
            db.fluent()
                .select()
                .from(PNET_KV_SUBCOLLECTION)
                .parent(&parent)
                .filter(|q| {
                    if let Some(ref upper) = hi {
                        q.for_all([
                            q.field("key").greater_than_or_equal(p),
                            q.field("key").less_than(upper.as_str()),
                        ])
                    } else {
                        q.field("key").greater_than_or_equal(p)
                    }
                })
                .order_by([("key", FirestoreQueryDirection::Ascending)])
                .limit(limit)
                .obj()
                .query()
                .await
                .context("list pnet_kv prefix")
                .map_err(Into::into)
        } else {
            db.fluent()
                .select()
                .from(PNET_KV_SUBCOLLECTION)
                .parent(&parent)
                .order_by([("updated_at", FirestoreQueryDirection::Descending)])
                .limit(limit)
                .obj()
                .query()
                .await
                .context("list pnet_kv recent")
                .map_err(Into::into)
        }
    }

    /// 1-read Firestore Aggregation `COUNT()` reconciliation for expired KV TTL drift.
    pub async fn count_live_kv(
        &self,
        net_id: &str,
        now: DateTime<Utc>,
    ) -> Result<u64, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let c =
                m.kv.iter()
                    .filter(|((nid, _), v)| nid == net_id && v.expires_at.0 > now)
                    .count();
            return Ok(c as u64);
        };
        let parent = Self::net_parent(db, net_id)?;
        let rows: Vec<CountRow> = db
            .fluent()
            .select()
            .from(PNET_KV_SUBCOLLECTION)
            .parent(&parent)
            .filter(|q| q.field("expires_at").greater_than(FirestoreTimestamp(now)))
            .aggregate(|a| a.fields([a.field("total").count()]))
            .obj()
            .query()
            .await
            .context("count live pnet_kv")?;
        Ok(rows.first().map(|r| r.total.max(0) as u64).unwrap_or(0))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn put_kv_atomic(
        &self,
        net_id: &str,
        key: &str,
        value: Option<serde_json::Value>,
        ciphertext_v1: Option<CiphertextV1Envelope>,
        tags: Vec<String>,
        byte_len: u64,
        expected_version: Option<u64>,
        updated_by: &str,
        expires_at: DateTime<Utc>,
        reconcile_hint: Option<(DateTime<Utc>, u64)>,
        now: DateTime<Utc>,
    ) -> Result<NetworkKvDoc, NetworkError> {
        let doc_id = kv_doc_id(key);
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), updated_by.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_write_content() {
                return Err(NetworkError::ForbiddenRole(
                    "readonly members cannot write KV entries".into(),
                ));
            }
            if net.privacy_mode == PrivacyMode::E2eeV1 {
                let valid_epoch = !net.rotation_required
                    && net.key_epoch >= net.min_write_epoch
                    && ciphertext_v1.as_ref().is_some_and(|e| {
                        e.epoch == net.key_epoch && e.epoch >= net.min_write_epoch
                    });
                if !valid_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        net_id,
                        net.key_epoch.max(net.min_write_epoch),
                    ));
                }
            }
            let existing =
                m.kv.get(&(net_id.to_string(), doc_id.clone()))
                    .filter(|d| d.expires_at.0 > now)
                    .cloned();
            let current_ver = existing.as_ref().map(|d| d.version).unwrap_or(0);
            if let Some(exp) = expected_version {
                if exp != current_ver {
                    let (ub, ua) = existing
                        .as_ref()
                        .map(|d| (d.updated_by.as_str(), d.updated_at.0.to_rfc3339()))
                        .unwrap_or(("", now.to_rfc3339()));
                    return Err(NetworkError::version_conflict(
                        key,
                        exp,
                        current_ver,
                        ub,
                        &ua,
                    ));
                }
            }
            let is_new = existing.is_none();
            if is_new {
                if let Some((observed_updated_at, reconciled)) = reconcile_hint {
                    if net.updated_at.0 == observed_updated_at {
                        net.kv_count = reconciled;
                    }
                }
                if net.kv_count >= u64::from(net.max_kv_entries) {
                    return Err(NetworkError::QuotaExceeded {
                        code: "kv_limit_reached",
                        message: format!("network reached max_kv_entries ({})", net.max_kv_entries),
                        retry_after_secs: None,
                    });
                }
            }
            let doc = NetworkKvDoc {
                key: key.to_string(),
                net_id: net_id.to_string(),
                value,
                ciphertext_v1,
                tags,
                byte_len,
                version: current_ver.saturating_add(1),
                updated_by: updated_by.to_string(),
                updated_at: FirestoreTimestamp(now),
                expires_at: FirestoreTimestamp(expires_at),
            };
            if is_new {
                net.kv_count = net.kv_count.saturating_add(1);
                net.updated_at = FirestoreTimestamp(now);
                m.networks.insert(net_id.to_string(), net);
            }
            m.kv.insert((net_id.to_string(), doc_id), doc.clone());
            return Ok(doc);
        };

        let nid = net_id.to_string();
        let key_owned = key.to_string();
        let did = doc_id.clone();
        let updated_by_owned = updated_by.to_string();
        let outcome: Result<NetworkKvDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let key_owned = key_owned.clone();
                    let did = did.clone();
                    let value = value.clone();
                    let ciphertext_v1 = ciphertext_v1.clone();
                    let tags = tags.clone();
                    let updated_by_owned = updated_by_owned.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&updated_by_owned)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_write_content() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "readonly members cannot write KV entries".into(),
                            )));
                        }
                        if net.privacy_mode == PrivacyMode::E2eeV1 {
                            let valid_epoch = !net.rotation_required
                                && net.key_epoch >= net.min_write_epoch
                                && ciphertext_v1.as_ref().is_some_and(|e| {
                                    e.epoch == net.key_epoch && e.epoch >= net.min_write_epoch
                                });
                            if !valid_epoch {
                                let min_req = net.key_epoch.max(net.min_write_epoch);
                                return Ok(Err(TxReject::Conflict {
                                    code: "epoch_rotation_required",
                                    message: format!(
                                        "network `{nid}` requires an owner/admin to publish signed epoch >= {min_req} before new e2ee_v1 writes are accepted"
                                    ),
                                    details: Some(serde_json::json!({
                                        "net_id": nid,
                                        "min_write_epoch": min_req,
                                    })),
                                }));
                            }
                        }
                        let existing_raw: Option<NetworkKvDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_KV_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&did)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let existing = existing_raw.filter(|d| d.expires_at.0 > now);
                        let current_ver = existing.as_ref().map(|d| d.version).unwrap_or(0);
                        if let Some(exp) = expected_version {
                            if exp != current_ver {
                                let (ub, ua) = existing
                                    .as_ref()
                                    .map(|d| (d.updated_by.clone(), d.updated_at.0.to_rfc3339()))
                                    .unwrap_or_else(|| (String::new(), now.to_rfc3339()));
                                return Ok(Err(TxReject::Conflict {
                                    code: "version_conflict",
                                    message: format!(
                                        "CAS version conflict on key `{key_owned}`: expected {exp}, current is {current_ver}"
                                    ),
                                    details: Some(serde_json::json!({
                                        "key": key_owned,
                                        "expected_version": exp,
                                        "current_version": current_ver,
                                        "updated_by": ub,
                                        "updated_at": ua,
                                    })),
                                }));
                            }
                        }
                        let is_new = existing.is_none();
                        if is_new {
                            if let Some((observed_updated_at, reconciled)) = reconcile_hint {
                                if net.updated_at.0 == observed_updated_at {
                                    net.kv_count = reconciled;
                                }
                            }
                            if net.kv_count >= u64::from(net.max_kv_entries) {
                                return Ok(Err(TxReject::QuotaExceeded {
                                    code: "kv_limit_reached",
                                    message: format!(
                                        "network reached max_kv_entries ({})",
                                        net.max_kv_entries
                                    ),
                                }));
                            }
                            net.kv_count = net.kv_count.saturating_add(1);
                            net.updated_at = FirestoreTimestamp(now);
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PRIVATE_NETWORKS_COLLECTION)
                                .document_id(&nid)
                                .object(&net)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                        }
                        let doc = NetworkKvDoc {
                            key: key_owned,
                            net_id: nid,
                            value,
                            ciphertext_v1,
                            tags,
                            byte_len,
                            version: current_ver.saturating_add(1),
                            updated_by: updated_by_owned,
                            updated_at: FirestoreTimestamp(now),
                            expires_at: FirestoreTimestamp(expires_at),
                        };
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_KV_SUBCOLLECTION)
                            .document_id(&did)
                            .parent(&net_parent)
                            .object(&doc)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(doc))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("put pnet_kv transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn delete_kv_atomic(
        &self,
        net_id: &str,
        actor_caip10: &str,
        key: &str,
        expected_version: Option<u64>,
        now: DateTime<Utc>,
    ) -> Result<bool, NetworkError> {
        let doc_id = kv_doc_id(key);
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            let Some(actor) = m
                .members
                .get(&(net_id.to_string(), actor_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_write_content() {
                return Err(NetworkError::ForbiddenRole(
                    "readonly members cannot delete KV entries".into(),
                ));
            }
            let existing =
                m.kv.get(&(net_id.to_string(), doc_id.clone()))
                    .filter(|d| d.expires_at.0 > now)
                    .cloned();
            if let Some(exp) = expected_version {
                let current_ver = existing.as_ref().map(|d| d.version).unwrap_or(0);
                if exp != current_ver {
                    let (ub, ua) = existing
                        .as_ref()
                        .map(|d| (d.updated_by.as_str(), d.updated_at.0.to_rfc3339()))
                        .unwrap_or(("", now.to_rfc3339()));
                    return Err(NetworkError::version_conflict(
                        key,
                        exp,
                        current_ver,
                        ub,
                        &ua,
                    ));
                }
            }
            if existing.is_none() {
                m.kv.remove(&(net_id.to_string(), doc_id));
                return Ok(false);
            }
            m.kv.remove(&(net_id.to_string(), doc_id));
            if let Some(net_mut) = m.networks.get_mut(net_id) {
                net_mut.kv_count = net_mut.kv_count.saturating_sub(1);
                net_mut.updated_at = FirestoreTimestamp(now);
            }
            return Ok(true);
        };

        let nid = net_id.to_string();
        let actor_w = actor_caip10.to_string();
        let key_owned = key.to_string();
        let did = doc_id.clone();
        let outcome: Result<bool, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let actor_w = actor_w.clone();
                    let key_owned = key_owned.clone();
                    let did = did.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&actor_w)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_write_content() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "readonly members cannot delete KV entries".into(),
                            )));
                        }
                        let existing_raw: Option<NetworkKvDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_KV_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&did)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let existing = existing_raw.filter(|d| d.expires_at.0 > now);
                        if let Some(exp) = expected_version {
                            let current_ver = existing.as_ref().map(|d| d.version).unwrap_or(0);
                            if exp != current_ver {
                                let (ub, ua) = existing
                                    .as_ref()
                                    .map(|d| (d.updated_by.clone(), d.updated_at.0.to_rfc3339()))
                                    .unwrap_or_else(|| (String::new(), now.to_rfc3339()));
                                return Ok(Err(TxReject::Conflict {
                                    code: "version_conflict",
                                    message: format!(
                                        "CAS version conflict on key `{key_owned}`: expected {exp}, current is {current_ver}"
                                    ),
                                    details: Some(serde_json::json!({
                                        "key": key_owned,
                                        "expected_version": exp,
                                        "current_version": current_ver,
                                        "updated_by": ub,
                                        "updated_at": ua,
                                    })),
                                }));
                            }
                        }
                        if existing.is_none() {
                            return Ok(Ok(false));
                        }
                        net.kv_count = net.kv_count.saturating_sub(1);
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&nid)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .delete()
                            .from(PNET_KV_SUBCOLLECTION)
                            .document_id(&did)
                            .parent(&net_parent)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(true))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("delete pnet_kv transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    // -----------------------------------------------------------------------
    // E2EE Key Bindings & Epochs
    // -----------------------------------------------------------------------

    pub async fn get_key_binding(
        &self,
        caip10: &str,
    ) -> Result<Option<KeyBindingDoc>, NetworkError> {
        validate_firestore_doc_id(caip10)?;
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.key_bindings.get(caip10).cloned());
        };
        db.fluent()
            .select()
            .by_id_in(PNET_KEY_BINDINGS_COLLECTION)
            .obj()
            .one(caip10)
            .await
            .context("get pnet_key_binding")
            .map_err(Into::into)
    }

    pub async fn save_key_binding(&self, doc: &KeyBindingDoc) -> Result<(), NetworkError> {
        validate_firestore_doc_id(&doc.wallet)?;
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            m.key_bindings.insert(doc.wallet.clone(), doc.clone());
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(PNET_KEY_BINDINGS_COLLECTION)
            .document_id(&doc.wallet)
            .object(doc)
            .execute::<()>()
            .await
            .context("save pnet_key_binding")
            .map_err(Into::into)
    }

    /// Transactionally store a wallet's signed X25519 key binding (`PN-AUD-5`):
    /// - Rejects `key_version < existing.key_version` (`409 key_version_rollback`).
    /// - At `key_version == existing.key_version`, allows idempotent exact replay
    ///   ONLY when `(enc_pk_hex, issued_at, expires_at_iso, wallet_sig)` match
    ///   verbatim; rejects any payload overwrite at the same version (`409 key_version_conflict`).
    pub async fn put_key_binding_atomic(
        &self,
        doc: &KeyBindingDoc,
    ) -> Result<(KeyBindingDoc, bool), NetworkError> {
        validate_firestore_doc_id(&doc.wallet)?;
        let check_existing = |existing: &KeyBindingDoc| -> Result<Option<KeyBindingDoc>, TxReject> {
            if doc.key_version < existing.key_version {
                return Err(TxReject::Conflict {
                    code: "key_version_rollback",
                    message: format!(
                        "key_version must be >= current version ({})",
                        existing.key_version
                    ),
                    details: None,
                });
            }
            if doc.key_version == existing.key_version {
                if doc.enc_pk_hex == existing.enc_pk_hex
                    && doc.issued_at == existing.issued_at
                    && doc.expires_at_iso == existing.expires_at_iso
                    && doc.wallet_sig.trim() == existing.wallet_sig.trim()
                {
                    return Ok(Some(existing.clone()));
                }
                return Err(TxReject::Conflict {
                    code: "key_version_conflict",
                    message: format!(
                        "key_version {} already exists with a different binding; increment key_version to rotate",
                        existing.key_version
                    ),
                    details: None,
                });
            }
            Ok(None)
        };

        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(existing) = m.key_bindings.get(&doc.wallet) {
                if let Some(replay) = check_existing(existing).map_err(TxReject::into_err)? {
                    return Ok((replay, false));
                }
            }
            m.key_bindings.insert(doc.wallet.clone(), doc.clone());
            return Ok((doc.clone(), true));
        };

        let doc_owned = doc.clone();
        let outcome: Result<(KeyBindingDoc, bool), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let doc_owned = doc_owned.clone();
                    Box::pin(async move {
                        let existing_opt: Option<KeyBindingDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_KEY_BINDINGS_COLLECTION)
                            .obj()
                            .one(&doc_owned.wallet)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        if let Some(ref existing) = existing_opt {
                            if doc_owned.key_version < existing.key_version {
                                return Ok(Err(TxReject::Conflict {
                                    code: "key_version_rollback",
                                    message: format!(
                                        "key_version must be >= current version ({})",
                                        existing.key_version
                                    ),
                                    details: None,
                                }));
                            }
                            if doc_owned.key_version == existing.key_version {
                                if doc_owned.enc_pk_hex == existing.enc_pk_hex
                                    && doc_owned.issued_at == existing.issued_at
                                    && doc_owned.expires_at_iso == existing.expires_at_iso
                                    && doc_owned.wallet_sig.trim() == existing.wallet_sig.trim()
                                {
                                    return Ok(Ok((existing.clone(), false)));
                                }
                                return Ok(Err(TxReject::Conflict {
                                    code: "key_version_conflict",
                                    message: format!(
                                        "key_version {} already exists with a different binding; increment key_version to rotate",
                                        existing.key_version
                                    ),
                                    details: None,
                                }));
                            }
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_KEY_BINDINGS_COLLECTION)
                            .document_id(&doc_owned.wallet)
                            .object(&doc_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((doc_owned, true)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("put pnet_key_binding transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    pub async fn get_epoch(
        &self,
        net_id: &str,
        epoch: u32,
    ) -> Result<Option<EpochBundleDoc>, NetworkError> {
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.epochs.get(&(net_id.to_string(), epoch)).cloned());
        };
        let parent = Self::net_parent(db, net_id)?;
        db.fluent()
            .select()
            .by_id_in(PNET_EPOCHS_SUBCOLLECTION)
            .parent(&parent)
            .obj()
            .one(&epoch_doc_id(epoch))
            .await
            .context("get pnet_epoch")
            .map_err(Into::into)
    }

    pub async fn publish_epoch_atomic(
        &self,
        bundle: &EpochBundleDoc,
        expected_membership_rev: u64,
        now: DateTime<Utc>,
    ) -> Result<PrivateNetworkDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(&bundle.net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if net.closed || is_expired(net.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if net.privacy_mode != PrivacyMode::E2eeV1 {
                return Err(NetworkError::BadRequest(
                    "epoch key bundles are only valid on privacy_mode='e2ee_v1' networks".into(),
                ));
            }
            let Some(actor) = m
                .members
                .get(&(bundle.net_id.clone(), bundle.admin_wallet.clone()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
            if is_expired(actor.expires_at.as_ref(), now) {
                return Err(NetworkError::NotFound);
            }
            if !actor.role.can_admin() {
                return Err(NetworkError::ForbiddenRole(
                    "only owner or admin may publish key epochs".into(),
                ));
            }
            if net.membership_rev != expected_membership_rev {
                return Err(NetworkError::Conflict {
                    code: "membership_changed",
                    message: "network membership changed while preparing epoch bundle; re-fetch active members and re-sign".into(),
                    details: Some(serde_json::json!({
                        "expected_membership_rev": expected_membership_rev,
                        "current_membership_rev": net.membership_rev,
                    })),
                });
            }
            let next_seq = net
                .key_epoch
                .checked_add(1)
                .ok_or_else(|| NetworkError::Conflict {
                    code: "epoch_overflow",
                    message: "network key_epoch reached u32::MAX".into(),
                    details: None,
                })?;
            let expected_next = net.min_write_epoch.max(next_seq);
            if bundle.epoch < expected_next {
                return Err(NetworkError::Conflict {
                    code: "stale_epoch",
                    message: format!("epoch must equal {expected_next} (got {})", bundle.epoch),
                    details: Some(serde_json::json!({ "expected_epoch": expected_next })),
                });
            }
            if bundle.epoch > expected_next {
                return Err(NetworkError::Conflict {
                    code: "invalid_epoch_jump",
                    message: format!(
                        "epoch must advance sequentially to {expected_next} (got {})",
                        bundle.epoch
                    ),
                    details: Some(serde_json::json!({ "expected_epoch": expected_next })),
                });
            }
            if m.epochs
                .contains_key(&(bundle.net_id.clone(), bundle.epoch))
            {
                return Err(NetworkError::Conflict {
                    code: "epoch_exists",
                    message: format!("epoch {} already exists", bundle.epoch),
                    details: None,
                });
            }
            net.key_epoch = bundle.epoch;
            net.min_write_epoch = net.min_write_epoch.max(1);
            if bundle.epoch >= net.min_write_epoch {
                net.rotation_required = false;
            }
            net.updated_at = FirestoreTimestamp(now);
            m.epochs
                .insert((bundle.net_id.clone(), bundle.epoch), bundle.clone());
            m.networks.insert(net.net_id.clone(), net.clone());
            return Ok(net);
        };

        let b = bundle.clone();
        let outcome: Result<PrivateNetworkDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let b = b.clone();
                    Box::pin(async move {
                        let net_opt: Option<PrivateNetworkDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj()
                            .one(&b.net_id)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut net) = net_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if net.closed || is_expired(net.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if net.privacy_mode != PrivacyMode::E2eeV1 {
                            return Ok(Err(TxReject::BadRequest(
                                "epoch key bundles are only valid on privacy_mode='e2ee_v1' networks"
                                    .into(),
                            )));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &b.net_id)
                            .map_err(backoff::Error::Permanent)?;
                        let actor_opt: Option<NetworkMemberDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_MEMBERS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&b.admin_wallet)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(actor) = actor_opt else {
                            return Ok(Err(TxReject::NotFound));
                        };
                        if is_expired(actor.expires_at.as_ref(), now) {
                            return Ok(Err(TxReject::NotFound));
                        }
                        if !actor.role.can_admin() {
                            return Ok(Err(TxReject::ForbiddenRole(
                                "only owner or admin may publish key epochs".into(),
                            )));
                        }
                        if net.membership_rev != expected_membership_rev {
                            return Ok(Err(TxReject::Conflict {
                                code: "membership_changed",
                                message: "network membership changed while preparing epoch bundle; re-fetch active members and re-sign".into(),
                                details: Some(serde_json::json!({
                                    "expected_membership_rev": expected_membership_rev,
                                    "current_membership_rev": net.membership_rev,
                                })),
                            }));
                        }
                        let Some(next_seq) = net.key_epoch.checked_add(1) else {
                            return Ok(Err(TxReject::Conflict {
                                code: "epoch_overflow",
                                message: "network key_epoch reached u32::MAX".into(),
                                details: None,
                            }));
                        };
                        let expected_next = net.min_write_epoch.max(next_seq);
                        if b.epoch < expected_next {
                            return Ok(Err(TxReject::Conflict {
                                code: "stale_epoch",
                                message: format!("epoch must equal {expected_next} (got {})", b.epoch),
                                details: Some(serde_json::json!({ "expected_epoch": expected_next })),
                            }));
                        }
                        if b.epoch > expected_next {
                            return Ok(Err(TxReject::Conflict {
                                code: "invalid_epoch_jump",
                                message: format!(
                                    "epoch must advance sequentially to {expected_next} (got {})",
                                    b.epoch
                                ),
                                details: Some(serde_json::json!({ "expected_epoch": expected_next })),
                            }));
                        }
                        let existing_epoch: Option<EpochBundleDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_EPOCHS_SUBCOLLECTION)
                            .parent(&net_parent)
                            .obj()
                            .one(&epoch_doc_id(b.epoch))
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        if existing_epoch.is_some() {
                            return Ok(Err(TxReject::Conflict {
                                code: "epoch_exists",
                                message: format!("epoch {} already exists", b.epoch),
                                details: None,
                            }));
                        }
                        net.key_epoch = b.epoch;
                        net.min_write_epoch = net.min_write_epoch.max(1);
                        if b.epoch >= net.min_write_epoch {
                            net.rotation_required = false;
                        }
                        net.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_EPOCHS_SUBCOLLECTION)
                            .document_id(epoch_doc_id(b.epoch))
                            .parent(&net_parent)
                            .object(&b)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PRIVATE_NETWORKS_COLLECTION)
                            .document_id(&net.net_id)
                            .object(&net)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(net))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("publish pnet_epoch transaction")?;
        outcome.map_err(TxReject::into_err)
    }

    // -----------------------------------------------------------------------
    // Quotas (per-wallet, per-network, per-IP24, global daily circuit breaker)
    // -----------------------------------------------------------------------

    pub async fn get_quota(
        &self,
        bucket_id: &str,
    ) -> Result<Option<NetworkQuotaDoc>, NetworkError> {
        validate_firestore_doc_id(bucket_id)?;
        let Some(ref db) = self.db else {
            let m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(m.quotas.get(bucket_id).cloned());
        };
        db.fluent()
            .select()
            .by_id_in(PNET_QUOTAS_COLLECTION)
            .obj()
            .one(bucket_id)
            .await
            .context("get pnet_quota")
            .map_err(Into::into)
    }

    /// Atomically read, check optional ceilings, and increment a daily quota
    /// bucket inside a Firestore transaction (or in-memory mutex). Returns
    /// `Ok(None)` without mutating storage if `max_writes` or `max_starter_nets`
    /// would be exceeded (`PN-AUD-8`).
    #[allow(clippy::too_many_arguments)]
    pub async fn try_bump_quota(
        &self,
        bucket_id: &str,
        add_writes: u64,
        max_writes: Option<u64>,
        add_doc_reads: u64,
        add_starter_nets: u64,
        max_starter_nets: Option<u64>,
        now: DateTime<Utc>,
    ) -> Result<Option<NetworkQuotaDoc>, NetworkError> {
        validate_firestore_doc_id(bucket_id)?;
        let expires_at = FirestoreTimestamp(
            now.checked_add_signed(Duration::days(limits::QUOTA_TTL_DAYS))
                .unwrap_or(now),
        );
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let mut doc = m.quotas.get(bucket_id).cloned().unwrap_or(NetworkQuotaDoc {
                writes: 0,
                doc_reads: 0,
                starter_nets_created: 0,
                expires_at: expires_at.clone(),
            });
            if let Some(cap) = max_writes {
                if doc.writes.saturating_add(add_writes) > cap {
                    return Ok(None);
                }
            }
            if let Some(cap) = max_starter_nets {
                if doc.starter_nets_created.saturating_add(add_starter_nets) > cap {
                    return Ok(None);
                }
            }
            doc.writes = doc.writes.saturating_add(add_writes);
            doc.doc_reads = doc.doc_reads.saturating_add(add_doc_reads);
            doc.starter_nets_created = doc.starter_nets_created.saturating_add(add_starter_nets);
            doc.expires_at = expires_at;
            m.quotas.insert(bucket_id.to_string(), doc.clone());
            return Ok(Some(doc));
        };

        let bid = bucket_id.to_string();
        let updated: Option<NetworkQuotaDoc> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let bid = bid.clone();
                    let expires_at = expires_at.clone();
                    Box::pin(async move {
                        let existing: Option<NetworkQuotaDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PNET_QUOTAS_COLLECTION)
                            .obj()
                            .one(&bid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let mut doc = existing.unwrap_or(NetworkQuotaDoc {
                            writes: 0,
                            doc_reads: 0,
                            starter_nets_created: 0,
                            expires_at: expires_at.clone(),
                        });
                        if let Some(cap) = max_writes {
                            if doc.writes.saturating_add(add_writes) > cap {
                                return Ok(None);
                            }
                        }
                        if let Some(cap) = max_starter_nets {
                            if doc.starter_nets_created.saturating_add(add_starter_nets) > cap {
                                return Ok(None);
                            }
                        }
                        doc.writes = doc.writes.saturating_add(add_writes);
                        doc.doc_reads = doc.doc_reads.saturating_add(add_doc_reads);
                        doc.starter_nets_created =
                            doc.starter_nets_created.saturating_add(add_starter_nets);
                        doc.expires_at = expires_at;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_QUOTAS_COLLECTION)
                            .document_id(&bid)
                            .object(&doc)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Some(doc))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("bump pnet_quota transaction")?;
        Ok(updated)
    }

    pub async fn bump_quota(
        &self,
        bucket_id: &str,
        add_writes: u64,
        add_doc_reads: u64,
        add_starter_nets: u64,
        now: DateTime<Utc>,
    ) -> Result<NetworkQuotaDoc, NetworkError> {
        self.try_bump_quota(
            bucket_id,
            add_writes,
            None,
            add_doc_reads,
            add_starter_nets,
            None,
            now,
        )
        .await?
        .ok_or_else(|| NetworkError::Internal(anyhow::anyhow!("unbounded bump_quota rejected")))
    }

    #[cfg(test)]
    pub(crate) fn wallet_tracker_for_test(
        &self,
        caip10: &str,
    ) -> Option<WalletMembershipTrackerDoc> {
        self.mem
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .wallet_trackers
            .get(caip10)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn expire_network_for_test(&self, net_id: &str, past: DateTime<Utc>) {
        let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(net) = m.networks.get_mut(net_id) {
            net.expires_at = Some(FirestoreTimestamp(past));
        }
    }
}
