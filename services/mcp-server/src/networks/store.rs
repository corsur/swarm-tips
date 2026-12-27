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

#[derive(Default)]
struct InMemoryStore {
    networks: HashMap<String, PrivateNetworkDoc>,
    members: HashMap<(String, String), NetworkMemberDoc>,
    wallet_links: HashMap<(String, String), WalletNetworkLinkDoc>,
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

    pub async fn create_network_bundle(
        &self,
        network: &PrivateNetworkDoc,
        owner_member: &NetworkMemberDoc,
        owner_link: &WalletNetworkLinkDoc,
        channels: &[NetworkChannelDoc],
        invites: &[InviteDoc],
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

        let net_parent = Self::net_parent(db, &network.net_id)?;
        let wallet_parent = Self::wallet_parent(db, &owner_member.wallet)?;
        db.fluent()
            .insert()
            .into(PRIVATE_NETWORKS_COLLECTION)
            .document_id(&network.net_id)
            .object(network)
            .execute::<()>()
            .await
            .context("insert private_network")?;
        db.fluent()
            .insert()
            .into(PNET_MEMBERS_SUBCOLLECTION)
            .document_id(&owner_member.wallet)
            .parent(&net_parent)
            .object(owner_member)
            .execute::<()>()
            .await
            .context("insert owner pnet_member")?;
        db.fluent()
            .insert()
            .into(PNET_LINKS_SUBCOLLECTION)
            .document_id(&network.net_id)
            .parent(&wallet_parent)
            .object(owner_link)
            .execute::<()>()
            .await
            .context("insert owner pnet_link")?;
        for c in channels {
            db.fluent()
                .insert()
                .into(PNET_CHANNELS_SUBCOLLECTION)
                .document_id(&c.slug)
                .parent(&net_parent)
                .object(c)
                .execute::<()>()
                .await
                .context("insert initial pnet_channel")?;
        }
        for inv in invites {
            db.fluent()
                .insert()
                .into(PNET_INVITES_COLLECTION)
                .document_id(&inv.token_hash)
                .object(inv)
                .execute::<()>()
                .await
                .context("insert initial pnet_invite")?;
        }
        Ok(())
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

    // -----------------------------------------------------------------------
    // Invites & Transactional Redemption / Revocation
    // -----------------------------------------------------------------------

    pub async fn insert_invite(&self, inv: &InviteDoc) -> Result<(), NetworkError> {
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

    pub async fn get_invite(&self, token_hash: &str) -> Result<Option<InviteDoc>, NetworkError> {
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
        alias: Option<String>,
        capabilities: Vec<String>,
        max_joined_for_caller: usize,
        active_joined_count: usize,
        now: DateTime<Utc>,
    ) -> Result<(PrivateNetworkDoc, NetworkMemberDoc), NetworkError> {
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
            if let Some(existing) = m
                .members
                .get(&(net.net_id.clone(), caller_caip10.to_string()))
            {
                return Ok((net, existing.clone()));
            }
            if active_joined_count >= max_joined_for_caller {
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
            m.invites.insert(token_hash.to_string(), inv);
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
        let outcome: Result<(PrivateNetworkDoc, NetworkMemberDoc), TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let th = th.clone();
                    let caller = caller.clone();
                    let alias = alias.clone();
                    let capabilities = capabilities.clone();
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
                        if active_joined_count >= max_joined_for_caller {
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
                        let wallet_parent = tx_db
                            .parent_path(WALLET_PNET_MEMBERSHIPS_COLLECTION, &caller)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PNET_INVITES_COLLECTION)
                            .document_id(&th)
                            .object(&inv)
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
            let Some(target) = m
                .members
                .get(&(net_id.to_string(), target_caip10.to_string()))
                .cloned()
            else {
                return Err(NetworkError::NotFound);
            };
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
            net.member_count = net.member_count.saturating_sub(1);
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
                        net.member_count = net.member_count.saturating_sub(1);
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
        channel: &NetworkChannelDoc,
        now: DateTime<Utc>,
    ) -> Result<NetworkChannelDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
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
        let ch = channel.clone();
        let outcome: Result<NetworkChannelDoc, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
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
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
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
        channel_doc: &NetworkChannelDoc,
    ) -> Result<(), NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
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
            m.channels.insert(
                (entry.net_id.clone(), channel_doc.slug.clone()),
                channel_doc.clone(),
            );
            return Ok(());
        };
        let chan_parent = Self::chan_parent(db, &entry.net_id, &entry.channel)?;
        let net_parent = Self::net_parent(db, &entry.net_id)?;
        db.fluent()
            .insert()
            .into(PNET_ENTRIES_SUBCOLLECTION)
            .document_id(&entry.entry_id)
            .parent(&chan_parent)
            .object(entry)
            .execute::<()>()
            .await
            .context("insert pnet_entry")?;
        db.fluent()
            .update()
            .in_col(PNET_CHANNELS_SUBCOLLECTION)
            .document_id(&channel_doc.slug)
            .parent(&net_parent)
            .object(channel_doc)
            .execute::<()>()
            .await
            .context("bump pnet_channel head")?;
        Ok(())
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
        reconciled_live_kv: Option<u64>,
        now: DateTime<Utc>,
    ) -> Result<NetworkKvDoc, NetworkError> {
        let doc_id = kv_doc_id(key);
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            if let Some(reconciled) = reconciled_live_kv {
                net.kv_count = reconciled;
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
            if is_new && net.kv_count >= u64::from(net.max_kv_entries) {
                return Err(NetworkError::QuotaExceeded {
                    code: "kv_limit_reached",
                    message: format!("network reached max_kv_entries ({})", net.max_kv_entries),
                    retry_after_secs: None,
                });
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
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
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
                            if let Some(reconciled) = reconciled_live_kv {
                                net.kv_count = reconciled;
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
        key: &str,
        expected_version: Option<u64>,
        now: DateTime<Utc>,
    ) -> Result<bool, NetworkError> {
        let doc_id = kv_doc_id(key);
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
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
            let removed = m.kv.remove(&(net_id.to_string(), doc_id)).is_some();
            if removed {
                if let Some(net) = m.networks.get_mut(net_id) {
                    net.kv_count = net.kv_count.saturating_sub(1);
                    net.updated_at = FirestoreTimestamp(now);
                }
            }
            return Ok(removed);
        };

        let nid = net_id.to_string();
        let key_owned = key.to_string();
        let did = doc_id.clone();
        let outcome: Result<bool, TxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let nid = nid.clone();
                    let key_owned = key_owned.clone();
                    let did = did.clone();
                    Box::pin(async move {
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &nid)
                            .map_err(backoff::Error::Permanent)?;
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
                        if let Some(mut net) = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PRIVATE_NETWORKS_COLLECTION)
                            .obj::<PrivateNetworkDoc>()
                            .one(&nid)
                            .await
                            .map_err(backoff::Error::Permanent)?
                        {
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
                        }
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
        now: DateTime<Utc>,
    ) -> Result<PrivateNetworkDoc, NetworkError> {
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut net) = m.networks.get(&bundle.net_id).cloned() else {
                return Err(NetworkError::NotFound);
            };
            let min_next = net.key_epoch.saturating_add(1).max(net.min_write_epoch);
            if bundle.epoch < min_next {
                return Err(NetworkError::Conflict {
                    code: "stale_epoch",
                    message: format!("epoch must be >= {min_next} (got {})", bundle.epoch),
                    details: Some(serde_json::json!({ "min_next_epoch": min_next })),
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
                        let min_next = net.key_epoch.saturating_add(1).max(net.min_write_epoch);
                        if b.epoch < min_next {
                            return Ok(Err(TxReject::Conflict {
                                code: "stale_epoch",
                                message: format!("epoch must be >= {min_next} (got {})", b.epoch),
                                details: Some(serde_json::json!({ "min_next_epoch": min_next })),
                            }));
                        }
                        let net_parent = tx_db
                            .parent_path(PRIVATE_NETWORKS_COLLECTION, &b.net_id)
                            .map_err(backoff::Error::Permanent)?;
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

    pub async fn bump_quota(
        &self,
        bucket_id: &str,
        add_writes: u64,
        add_doc_reads: u64,
        add_starter_nets: u64,
        now: DateTime<Utc>,
    ) -> Result<NetworkQuotaDoc, NetworkError> {
        validate_firestore_doc_id(bucket_id)?;
        let expires_at = FirestoreTimestamp(
            now.checked_add_signed(Duration::days(limits::QUOTA_TTL_DAYS))
                .unwrap_or(now),
        );
        let Some(ref db) = self.db else {
            let mut m = self.mem.lock().unwrap_or_else(|p| p.into_inner());
            let entry = m
                .quotas
                .entry(bucket_id.to_string())
                .or_insert_with(|| NetworkQuotaDoc {
                    writes: 0,
                    doc_reads: 0,
                    starter_nets_created: 0,
                    expires_at: expires_at.clone(),
                });
            entry.writes = entry.writes.saturating_add(add_writes);
            entry.doc_reads = entry.doc_reads.saturating_add(add_doc_reads);
            entry.starter_nets_created =
                entry.starter_nets_created.saturating_add(add_starter_nets);
            entry.expires_at = expires_at;
            return Ok(entry.clone());
        };

        let existing = self.get_quota(bucket_id).await?;
        let mut doc = existing.unwrap_or(NetworkQuotaDoc {
            writes: 0,
            doc_reads: 0,
            starter_nets_created: 0,
            expires_at: expires_at.clone(),
        });
        doc.writes = doc.writes.saturating_add(add_writes);
        doc.doc_reads = doc.doc_reads.saturating_add(add_doc_reads);
        doc.starter_nets_created = doc.starter_nets_created.saturating_add(add_starter_nets);
        doc.expires_at = expires_at;
        db.fluent()
            .update()
            .in_col(PNET_QUOTAS_COLLECTION)
            .document_id(bucket_id)
            .object(&doc)
            .execute::<()>()
            .await
            .context("update pnet_quota")?;
        Ok(doc)
    }
}
