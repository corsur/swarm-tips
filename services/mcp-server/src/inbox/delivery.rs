//! Atomic keyed delivery: receipt, recipient message, sent copy and accounting
//! commit together. A retry cannot send again, even after a lost HTTP response.
use super::*;
use backoff::Error::Permanent;
use sha2::{Digest, Sha256};

const COLLECTION: &str = "inbox_send_deliveries";

#[derive(Clone, Serialize, Deserialize)]
struct Delivery {
    fingerprint: String,
    receipt: SendReceipt,
}

pub(super) fn validate_key(key: &str) -> Result<(), InboxRejection> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(InboxRejection::InvalidRequest(
            "delivery_key must contain 1–128 ASCII letters, digits, underscores or hyphens".into(),
        ));
    }
    Ok(())
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hex::encode(hash.finalize())
}

type TransactionError = backoff::Error<firestore::errors::FirestoreError>;
type DeliveryOutcome = Result<(SendReceipt, bool, bool), InboxRejection>;

#[derive(Clone)]
struct ProposedDelivery {
    id: String,
    fingerprint: String,
    message: InboxMessageDoc,
    limit: u32,
    bug_report_limit: u32,
    quota_expiry: FirestoreTimestamp,
}

struct Accounting {
    quota_id: String,
    quota: QuotaDoc,
    thread: ThreadMetaDoc,
    mailbox: MailboxMetaDoc,
}

impl Accounting {
    async fn load(db: &FirestoreDb, proposed: &ProposedDelivery) -> Result<Self, TransactionError> {
        let doc = &proposed.message;
        let parent = db
            .parent_path(MAILBOXES_COLLECTION, &doc.to_wallet)
            .map_err(Permanent)?;
        let day = quota_day(doc.sent_at.0);
        let quota_id = quota_doc_id(&doc.from_wallet, &day);
        let quota: Option<QuotaDoc> = db
            .fluent()
            .select()
            .by_id_in(INBOX_QUOTAS_COLLECTION)
            .obj()
            .one(&quota_id)
            .await
            .map_err(Permanent)?;
        let thread: Option<ThreadMetaDoc> = db
            .fluent()
            .select()
            .by_id_in(INBOX_THREADS_SUBCOLLECTION)
            .parent(&parent)
            .obj()
            .one(&doc.thread_id)
            .await
            .map_err(Permanent)?;
        let mailbox: Option<MailboxMetaDoc> = db
            .fluent()
            .select()
            .by_id_in(MAILBOXES_COLLECTION)
            .obj()
            .one(&doc.to_wallet)
            .await
            .map_err(Permanent)?;
        Ok(Self {
            quota_id,
            quota: quota.unwrap_or(QuotaDoc {
                wallet: doc.from_wallet.clone(),
                date: day,
                sends: 0,
                reads: 0,
                posts: 0,
                bug_reports: 0,
                expires_at: proposed.quota_expiry.clone(),
            }),
            thread: thread.unwrap_or(ThreadMetaDoc {
                thread_id: doc.thread_id.clone(),
                message_count: 0,
                muted: false,
                reported: false,
                bug_report_quarantined: false,
                last_msg_at: None,
                expires_at: None,
            }),
            mailbox: mailbox.unwrap_or(MailboxMetaDoc {
                wallet: doc.to_wallet.clone(),
                unread_count: 0,
                latest_cursor: String::new(),
                read_watermark: String::new(),
                updated_at: doc.sent_at.clone(),
            }),
        })
    }

    fn record(&mut self, proposed: &ProposedDelivery) -> Result<SendReceipt, InboxRejection> {
        let doc = &proposed.message;
        if self.quota.sends >= i64::from(proposed.limit) {
            return Err(InboxRejection::SendQuotaExceeded {
                limit: proposed.limit,
            });
        }
        let is_bug_report = doc.intent.as_deref() == Some("bug_report");
        if is_bug_report && self.quota.bug_reports >= i64::from(proposed.bug_report_limit) {
            return Err(InboxRejection::BugReportQuotaExceeded {
                limit: proposed.bug_report_limit,
            });
        }
        if self.thread.muted {
            return Err(InboxRejection::ThreadMuted);
        }
        let active_thread_count = effective_thread_message_count(Some(&self.thread), doc.sent_at.0);
        if active_thread_count >= limits::THREAD_MESSAGE_CAP {
            return Err(InboxRejection::ThreadFull);
        }
        self.quota.sends = self.quota.sends.saturating_add(1);
        if is_bug_report {
            self.quota.bug_reports = self.quota.bug_reports.saturating_add(1);
            // Sticky quarantine on the thread doc (`GAME-8`): once set, never cleared
            // by subsequent follow-up messages without `intent: "bug_report"`.
            self.thread.bug_report_quarantined = true;
        }
        self.thread.message_count = active_thread_count.saturating_add(1);
        self.thread.last_msg_at = Some(doc.sent_at.clone());
        self.thread.expires_at = doc
            .sent_at
            .0
            .checked_add_signed(chrono::Duration::days(limits::THREAD_TTL_DAYS))
            .map(FirestoreTimestamp);
        self.mailbox.unread_count = self.mailbox.unread_count.saturating_add(1);
        if doc.msg_id > self.mailbox.latest_cursor {
            self.mailbox.latest_cursor = doc.msg_id.clone();
        }
        self.mailbox.updated_at = doc.sent_at.clone();
        Ok(SendReceipt {
            msg_id: doc.msg_id.clone(),
            to: doc.to_wallet.clone(),
            thread_id: doc.thread_id.clone(),
            intent: doc.intent.clone(),
            bytes: doc.body.len(),
            expires_at: doc.expires_at.as_ref().map(|t| t.0),
            sends_remaining_today: u32::try_from(
                i64::from(proposed.limit)
                    .saturating_sub(self.quota.sends)
                    .max(0),
            )
            .unwrap_or(0),
        })
    }

    fn persist(
        &self,
        db: &FirestoreDb,
        tx: &mut firestore::FirestoreTransaction<'_>,
        doc: &InboxMessageDoc,
    ) -> Result<(), TransactionError> {
        let parent = db
            .parent_path(MAILBOXES_COLLECTION, &doc.to_wallet)
            .map_err(Permanent)?;
        db.fluent()
            .update()
            .in_col(INBOX_QUOTAS_COLLECTION)
            .document_id(&self.quota_id)
            .object(&self.quota)
            .add_to_transaction(tx)
            .map_err(Permanent)?;
        db.fluent()
            .update()
            .in_col(INBOX_THREADS_SUBCOLLECTION)
            .document_id(&doc.thread_id)
            .parent(&parent)
            .object(&self.thread)
            .add_to_transaction(tx)
            .map_err(Permanent)?;
        db.fluent()
            .update()
            .in_col(MAILBOXES_COLLECTION)
            .document_id(&doc.to_wallet)
            .object(&self.mailbox)
            .add_to_transaction(tx)
            .map_err(Permanent)?;
        db.fluent()
            .update()
            .in_col(INBOX_MESSAGES_SUBCOLLECTION)
            .document_id(&doc.msg_id)
            .parent(&parent)
            .object(doc)
            .add_to_transaction(tx)
            .map_err(Permanent)?;
        if mailbox_address(&doc.from_wallet).is_ok() {
            let parent = db
                .parent_path(MAILBOXES_COLLECTION, &doc.from_wallet)
                .map_err(Permanent)?;
            let mirror = InboxMessageDoc {
                direction: DIRECTION_SENT.into(),
                ..doc.clone()
            };
            db.fluent()
                .update()
                .in_col(INBOX_SENT_SUBCOLLECTION)
                .document_id(&doc.msg_id)
                .parent(&parent)
                .object(&mirror)
                .add_to_transaction(tx)
                .map_err(Permanent)?;
        }
        Ok(())
    }
}

async fn commit(
    db: FirestoreDb,
    tx: &mut firestore::FirestoreTransaction<'_>,
    proposed: ProposedDelivery,
) -> Result<DeliveryOutcome, TransactionError> {
    let existing: Option<Delivery> = db
        .fluent()
        .select()
        .by_id_in(COLLECTION)
        .obj()
        .one(&proposed.id)
        .await
        .map_err(Permanent)?;
    if let Some(existing) = existing {
        return Ok(if existing.fingerprint == proposed.fingerprint {
            Ok((existing.receipt, false, false))
        } else {
            Err(InboxRejection::InvalidRequest(
                "delivery_key was already used with different message content".into(),
            ))
        });
    }
    let mut accounting = Accounting::load(&db, &proposed).await?;
    let receipt = match accounting.record(&proposed) {
        Ok(receipt) => receipt,
        Err(error) => return Ok(Err(error)),
    };
    let thread_quarantined = accounting.thread.bug_report_quarantined;
    accounting.persist(&db, tx, &proposed.message)?;
    db.fluent()
        .update()
        .in_col(COLLECTION)
        .document_id(&proposed.id)
        .object(&Delivery {
            fingerprint: proposed.fingerprint,
            receipt: receipt.clone(),
        })
        .add_to_transaction(tx)
        .map_err(Permanent)?;
    Ok(Ok((receipt, true, thread_quarantined)))
}

impl Inbox {
    pub(super) async fn send_keyed(
        &self,
        req: SendRequest,
        to: String,
        thread_id: String,
        intent: Option<String>,
        key: &str,
    ) -> Result<SendReceipt, InboxError> {
        let now = chrono::Utc::now();
        let unproven_cluster_key = if req.tier == SenderTier::Unproven {
            self.check_unproven_cluster_quota(
                req.ip_cluster.as_deref(),
                "sends",
                self.unproven_ip_cluster_sends_per_day(),
                now,
            )
            .await?
        } else {
            None
        };
        let quota_expiry = now
            .checked_add_signed(chrono::Duration::days(limits::QUOTA_TTL_DAYS))
            .context("quota expiry overflow")?;
        let msg_expires_at = now
            .checked_add_signed(chrono::Duration::days(limits::MESSAGE_TTL_DAYS))
            .context("message expiry overflow")?;
        let proposed = ProposedDelivery {
            id: digest(&["inbox-delivery-v1", &req.from, key]),
            fingerprint: digest(&[&to, &thread_id, intent.as_deref().unwrap_or(""), &req.body]),
            limit: effective_send_limit_for_support_flag(
                self.is_support_sender_wallet(&req.from),
                req.tier,
                is_support_mailbox(&to),
                req.seed,
            ),
            bug_report_limit: effective_bug_report_limit(req.tier, req.seed),
            quota_expiry: FirestoreTimestamp(quota_expiry),
            message: InboxMessageDoc {
                schema: MESSAGE_SCHEMA.into(),
                msg_id: new_msg_id(now),
                from_wallet: req.from.clone(),
                to_wallet: to.clone(),
                thread_id: thread_id.clone(),
                intent,
                body: req.body.clone(),
                sent_at: FirestoreTimestamp(now),
                expires_at: Some(FirestoreTimestamp(msg_expires_at)),
                seed: req.seed,
                direction: DIRECTION_RECEIVED.into(),
            },
        };
        let (receipt, fresh, thread_quarantined) = self
            .db
            .run_transaction_with_options(
                |db, tx| Box::pin(commit(db, tx, proposed.clone())),
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(chrono::Duration::seconds(15)),
            )
            .await
            .context("commit keyed inbox delivery")??;
        if fresh {
            let _ = self
                .consume_unproven_cluster_quota(unproven_cluster_key.as_ref(), "sends", now)
                .await;
            self.archive_inbox_message_with_raw(
                &proposed.message,
                Some(req.tier),
                req.raw_from.as_deref(),
                Some(&req.to_wallet),
            );
            self.notify_recipient_webhook(&to, &req.from, &thread_id, &receipt.msg_id, now)
                .await;
            self.notify_support_responder(
                &to,
                &req.from,
                &thread_id,
                &receipt.msg_id,
                &req.body,
                proposed.message.intent.as_deref(),
                thread_quarantined,
                req.tier,
                req.ip_cluster.as_deref(),
            )
            .await;
        }
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_are_bounded_and_scoped_without_tuple_ambiguity() {
        for key in ["", "has/slash", "é"] {
            assert!(validate_key(key).is_err());
        }
        assert!(validate_key(&"a".repeat(129)).is_err());
        assert!(validate_key("support_123-abc").is_ok());
        assert_ne!(digest(&["ab", "c"]), digest(&["a", "bc"]));
        assert_ne!(digest(&["alice", "same"]), digest(&["bob", "same"]));
    }

    #[test]
    fn game8_accounting_record_sets_and_preserves_sticky_bug_report_quarantine() {
        let now = chrono::Utc::now();
        let expiry = FirestoreTimestamp(now + chrono::Duration::days(3));
        let mut acct = Accounting {
            quota_id: "q:1".into(),
            quota: QuotaDoc {
                wallet: "solana:main:AAA".into(),
                date: "20261225".into(),
                sends: 0,
                reads: 0,
                bug_reports: 0,
                posts: 0,
                expires_at: expiry.clone(),
            },
            thread: ThreadMetaDoc {
                thread_id: "t-sec".into(),
                message_count: 0,
                muted: false,
                reported: false,
                bug_report_quarantined: false,
                last_msg_at: None,
                expires_at: None,
            },
            mailbox: MailboxMetaDoc {
                wallet: default_recipient_wallet(),
                unread_count: 0,
                latest_cursor: String::new(),
                read_watermark: String::new(),
                updated_at: FirestoreTimestamp(now),
            },
        };
        let mk_proposed = |intent: Option<&str>, body: &str| ProposedDelivery {
            id: format!("del-{body}"),
            fingerprint: format!("fp-{body}"),
            limit: 50,
            bug_report_limit: 5,
            quota_expiry: expiry.clone(),
            message: InboxMessageDoc {
                schema: MESSAGE_SCHEMA.into(),
                msg_id: format!("msg-{body}"),
                from_wallet: "solana:main:AAA".into(),
                to_wallet: default_recipient_wallet(),
                thread_id: "t-sec".into(),
                intent: intent.map(str::to_string),
                body: body.into(),
                sent_at: FirestoreTimestamp(now),
                expires_at: Some(expiry.clone()),
                seed: false,
                direction: DIRECTION_RECEIVED.into(),
            },
        };

        // 1. First message with intent="bug_report" flips sticky quarantine true.
        acct.record(&mk_proposed(Some("bug_report"), "disclosure"))
            .unwrap();
        assert!(
            acct.thread.bug_report_quarantined,
            "GAME-8: bug_report must set bug_report_quarantined=true"
        );
        assert!(
            !should_notify_support_responder_for_thread(
                Some("bug_report"),
                acct.thread.bug_report_quarantined,
                false
            ),
            "GAME-8: bug_report blocks auto-responder"
        );

        // 2. Follow-up message WITHOUT intent="bug_report" MUST keep sticky quarantine true!
        acct.record(&mk_proposed(Some("question"), "followup"))
            .unwrap();
        assert!(
            acct.thread.bug_report_quarantined,
            "GAME-8: follow-up without bug_report intent must NOT clear bug_report_quarantined"
        );
        assert!(
            !should_notify_support_responder_for_thread(
                Some("question"),
                acct.thread.bug_report_quarantined,
                false
            ),
            "GAME-8: quarantined thread must block auto-responder on follow-ups"
        );
    }
    #[tokio::test]
    #[ignore = "dedicated isolated Firestore database"]
    async fn keyed_delivery_is_atomic_and_sender_scoped() {
        use solana_sdk::signer::Signer;
        let project = std::env::var("SETTLEMENT_TEST_PROJECT").expect("explicit project");
        let database = std::env::var("SETTLEMENT_TEST_DATABASE").expect("explicit database");
        assert_eq!(database, "combined-candidate-verification");
        let db = Arc::new(
            FirestoreDb::with_options(
                firestore::FirestoreDbOptions::new(project).with_database_id(database),
            )
            .await
            .unwrap(),
        );
        let wallet = || {
            mailbox_address(&solana_sdk::signature::Keypair::new().pubkey().to_string()).unwrap()
        };
        let sender = wallet();
        let recipient = wallet();
        let inbox = Inbox::new(db.clone(), None, String::new(), String::new(), None);
        let request = |body: &str| SendRequest {
            from: sender.clone(),
            raw_from: None,
            to_wallet: recipient.clone(),
            body: body.into(),
            thread_id: Some("delivery-check".into()),
            intent: None,
            tier: SenderTier::WalletVerified,
            seed: true,
            ip_cluster: None,
        };
        let (a, b) = tokio::join!(
            inbox.send_message_with_key(request("synthetic"), Some("retry")),
            inbox.send_message_with_key(request("synthetic"), Some("retry"))
        );
        let a = a.unwrap();
        assert_eq!(a.msg_id, b.unwrap().msg_id);
        assert_eq!(
            a.msg_id,
            inbox
                .send_message_with_key(request("synthetic"), Some("retry"))
                .await
                .unwrap()
                .msg_id
        );
        assert!(inbox
            .send_message_with_key(request("changed"), Some("retry"))
            .await
            .is_err());
        let quota = inbox
            .read_quota(&sender, &quota_day(chrono::Utc::now()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.sends, 1);
        for (owner, collection) in [
            (&recipient, INBOX_MESSAGES_SUBCOLLECTION),
            (&sender, INBOX_SENT_SUBCOLLECTION),
        ] {
            let rows: Vec<InboxMessageDoc> = db
                .fluent()
                .select()
                .from(collection)
                .parent(inbox.mailbox_parent(owner).unwrap())
                .obj()
                .query()
                .await
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].msg_id, a.msg_id);
        }
        let mut other = request("synthetic");
        other.from = wallet();
        assert_ne!(
            a.msg_id,
            inbox
                .send_message_with_key(other, Some("retry"))
                .await
                .unwrap()
                .msg_id
        );
    }
}
