//! SQLite replica store using the shared atomic schema-v3 migration.

use std::path::{Path, PathBuf};

use pharos_protocol::chat::ConversationRef;
use pharos_store_schema::{paths, tables};
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ReplicaStoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("schema: {0}")]
    Schema(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustGroupRow {
    pub id: String,
    pub membership_epoch: i64,
    pub meta_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentityRow {
    pub device_id: String,
    pub public_key_pem: String,
    pub meta_json: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageRow {
    pub id: String,
    pub conversation: ConversationRef,
    pub author_member_id: Option<String>,
    pub author_nick: String,
    pub text: String,
    pub ts: f64,
    pub reply_to_message_id: Option<String>,
    pub target_member_ids_json: String,
    pub attachments_json: String,
}

pub struct ReplicaStore {
    conn: Connection,
    path: PathBuf,
}

impl ReplicaStore {
    /// Build the same durable batch served by the peer RPC, without networking.
    pub fn sync_pull(
        &self,
        request: &crate::ReplicaSyncPullRequest,
    ) -> Result<crate::ReplicaSyncPullResponse, ReplicaStoreError> {
        // Metadata, page and anchors must describe one consistent snapshot.
        let tx = self.conn.unchecked_transaction()?;
        let rows = self.messages_since(
            request.conversation.as_ref(),
            request.cursor.as_ref(),
            request.limit,
        )?;
        let next_cursor = rows
            .last()
            .map(|m| crate::ReplicaMessageCursor {
                ts: m.ts,
                message_id: m.id.clone(),
            })
            .or_else(|| request.cursor.clone());
        let messages = rows
            .into_iter()
            .map(crate::handle::synced_message)
            .collect();
        let (mut channels, mut threads) = self.conversation_snapshots()?;
        if let Some(scope) = &request.conversation {
            channels.retain(|c| c.channel_id == scope.channel_id());
            threads.retain(|t| {
                t.channel_id == scope.channel_id()
                    && scope.thread_id().is_none_or(|id| t.thread_id == id)
            });
        }
        let mut root_messages = Vec::new();
        let mut included = std::collections::BTreeSet::new();
        for thread in &threads {
            if let Some(root) = &thread.root_message_id {
                if !included.insert((thread.channel_id.clone(), root.clone())) {
                    continue;
                }
                let row = self.conn.query_row(
                    "SELECT id,channel_id,author_member_id,author_nick,text,ts,reply_to_message_id,target_member_ids_json,attachments_json,thread_id FROM chat_messages WHERE channel_id=?1 AND id=?2 AND thread_id IS NULL",
                    params![thread.channel_id, root], map_message)?;
                root_messages.push(crate::handle::synced_message(row));
            }
        }
        tx.commit()?;
        Ok(crate::ReplicaSyncPullResponse {
            channels,
            threads,
            messages,
            root_messages,
            next_cursor,
        })
    }

    pub fn apply_sync_pull(
        &self,
        batch: &crate::ReplicaSyncPullResponse,
    ) -> Result<(), ReplicaStoreError> {
        let messages: Vec<_> = batch
            .messages
            .iter()
            .map(crate::handle::message_row)
            .collect();
        let roots: Vec<_> = batch
            .root_messages
            .iter()
            .map(crate::handle::message_row)
            .collect();
        self.apply_sync(&batch.channels, &batch.threads, &roots, &messages)
    }

    pub fn upsert_channel(&self, channel: &crate::SyncedChannel) -> Result<(), ReplicaStoreError> {
        self.conn.execute("INSERT INTO channels (id,title,created_at,deleted) VALUES (?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET title=excluded.title,deleted=MAX(channels.deleted,excluded.deleted)",params![channel.channel_id,channel.title,channel.created_at,channel.deleted])?;
        Ok(())
    }
    pub fn upsert_thread(&self, thread: &crate::SyncedThread) -> Result<(), ReplicaStoreError> {
        let parent: Option<String> = self
            .conn
            .query_row(
                "SELECT channel_id FROM chat_threads WHERE id=?1",
                [&thread.thread_id],
                |r| r.get(0),
            )
            .optional()?;
        if parent.as_ref().is_some_and(|p| p != &thread.channel_id) {
            return Err(ReplicaStoreError::Schema(
                "immutable thread parent mismatch".into(),
            ));
        }
        self.conn.execute("INSERT INTO chat_threads (id,channel_id,title,root_message_id,status,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO UPDATE SET title=excluded.title,status=excluded.status,updated_at=excluded.updated_at WHERE excluded.updated_at>=chat_threads.updated_at",params![thread.thread_id,thread.channel_id,thread.title,thread.root_message_id,thread.status,thread.created_at,thread.updated_at])?;
        Ok(())
    }
    pub fn conversation_snapshots(
        &self,
    ) -> Result<(Vec<crate::SyncedChannel>, Vec<crate::SyncedThread>), ReplicaStoreError> {
        let channels = self
            .conn
            .prepare("SELECT id,title,created_at,deleted FROM channels ORDER BY id")?
            .query_map([], |r| {
                Ok(crate::SyncedChannel {
                    channel_id: r.get(0)?,
                    title: r.get(1)?,
                    created_at: r.get(2)?,
                    deleted: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let threads=self.conn.prepare("SELECT channel_id,id,title,root_message_id,status,created_at,updated_at FROM chat_threads ORDER BY channel_id,id")?.query_map([],|r|Ok(crate::SyncedThread {channel_id:r.get(0)?,thread_id:r.get(1)?,title:r.get(2)?,root_message_id:r.get(3)?,status:r.get(4)?,created_at:r.get(5)?,updated_at:r.get(6)?}))?.collect::<rusqlite::Result<_>>()?;
        Ok((channels, threads))
    }
    pub fn apply_sync(
        &self,
        channels: &[crate::SyncedChannel],
        threads: &[crate::SyncedThread],
        root_messages: &[MessageRow],
        messages: &[MessageRow],
    ) -> Result<(), ReplicaStoreError> {
        if root_messages
            .iter()
            .any(|m| m.conversation.thread_id().is_some())
        {
            return Err(ReplicaStoreError::Schema(
                "replica root dependencies must belong to a parent main stream".into(),
            ));
        }
        let tx = self.conn.unchecked_transaction()?;
        for channel in channels {
            self.upsert_channel(channel)?;
        }
        for message in root_messages
            .iter()
            .chain(messages.iter())
            .filter(|m| m.conversation.thread_id().is_none())
        {
            self.upsert_message(message)?;
        }
        for thread in threads {
            self.upsert_thread(thread)?;
        }
        for message in messages
            .iter()
            .filter(|m| m.conversation.thread_id().is_some())
        {
            self.upsert_message(message)?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Open `{data_dir}/mesh/replica.sqlite3`, creating dirs and applying migrations.
    pub fn open(data_dir: &Path) -> Result<Self, ReplicaStoreError> {
        Self::open_mesh_dir(&data_dir.join(paths::MESH_DIR))
    }

    /// Open the replica directly beside the persisted mesh identity/endpoint.
    /// Transport callers already have a mesh directory; do not append it again.
    pub fn open_mesh_dir(mesh_dir: &Path) -> Result<Self, ReplicaStoreError> {
        if crate::authority_material_exists(&mesh_dir.join(crate::NODE_CONFIGURATION_FENCE))?
            || crate::authority_material_exists(&mesh_dir.join(crate::NODE_AUTHORITY_DB))?
            || crate::authority_material_exists(&mesh_dir.join(crate::NODE_MODE_MARKER))?
        {
            return Err(ReplicaStoreError::Schema(
                "node authority root cannot be opened as a legacy replica".into(),
            ));
        }
        if !crate::authority_material_exists(&mesh_dir.join(paths::REPLICA_DB))? {
            for name in [
                "node-identity.json",
                "signing.key",
                "peers.json",
                "iroh-secret.key",
                "action-receipts.sqlite3",
            ] {
                if crate::authority_material_exists(&mesh_dir.join(name))? {
                    return Err(ReplicaStoreError::Schema(
                        "identity or control material without legacy authority requires explicit recovery".into(),
                    ));
                }
            }
        }
        let legacy = mesh_dir.join(paths::MESH_DIR).join(paths::REPLICA_DB);
        if legacy.try_exists()? {
            let old =
                Connection::open_with_flags(&legacy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let has_conversations: bool = old.query_row(
                "SELECT EXISTS(SELECT 1 FROM channels) OR EXISTS(SELECT 1 FROM chat_threads) OR EXISTS(SELECT 1 FROM chat_messages)",
                [], |row| row.get(0),
            )?;
            if has_conversations {
                return Err(ReplicaStoreError::Schema(
                    "populated legacy nested replica requires explicit reconciliation; original data preserved".into(),
                ));
            }
        }
        std::fs::create_dir_all(mesh_dir)?;
        let path = mesh_dir.join(paths::REPLICA_DB);
        let conn = Connection::open(&path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        let mut store = Self { conn, path };
        store.migrate()?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Storage boundary for already verified signed pairing claims. This does
    /// not activate a peer route or replace the owning trust-group identity.
    pub fn record_pairing(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        crate::pairing_receipts::record(&self.conn, registration, observed_at_ms, None)
    }

    pub fn pairing_receipt_for_invitation(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingReceipt>, ReplicaStoreError> {
        crate::pairing_receipts::for_invitation(&self.conn, issuer, digest)
    }

    /// Mesh-verified public configuration plan, atomic with a fresh receipt/key pin.
    pub fn record_pairing_publication(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
        plan_json: &str,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        crate::pairing_receipts::record(&self.conn, registration, observed_at_ms, Some(plan_json))
    }

    pub fn pairing_publications(
        &self,
        pending_only: bool,
    ) -> Result<Vec<crate::PairingPublication>, ReplicaStoreError> {
        crate::pairing_receipts::publications(&self.conn, pending_only)
    }

    pub fn complete_pairing_publication(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<(), ReplicaStoreError> {
        crate::pairing_receipts::complete_publication(&self.conn, issuer, digest)
    }

    fn migrate(&mut self) -> Result<(), ReplicaStoreError> {
        pharos_store_schema::migrate_chat_v3(&mut self.conn)?;
        Ok(())
    }

    pub fn pairing_join(
        &self,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        crate::pairing_joins::get(&self.conn, digest)
    }

    pub fn pending_pairing_join(
        &self,
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        crate::pairing_joins::pending(&self.conn)
    }

    pub fn prepare_pairing_join(
        &self,
        claim: &crate::PairingJoinRegistration,
    ) -> Result<(), ReplicaStoreError> {
        crate::pairing_joins::prepare(&self.conn, claim)
    }

    pub fn complete_pairing_join(&self, digest: &[u8; 32]) -> Result<(), ReplicaStoreError> {
        crate::pairing_joins::complete(&self.conn, digest)
    }

    pub fn upsert_trust_group(
        &self,
        id: &str,
        membership_epoch: i64,
        meta_json: &str,
    ) -> Result<(), ReplicaStoreError> {
        self.conn.execute(
            &format!(
                "INSERT INTO {}(id, membership_epoch, meta_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET membership_epoch=excluded.membership_epoch,
                 meta_json=excluded.meta_json",
                tables::TRUST_GROUPS
            ),
            params![id, membership_epoch, meta_json],
        )?;
        Ok(())
    }

    pub fn get_trust_group(&self, id: &str) -> Result<Option<TrustGroupRow>, ReplicaStoreError> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT id, membership_epoch, meta_json FROM {} WHERE id = ?1",
                    tables::TRUST_GROUPS
                ),
                params![id],
                |r| {
                    Ok(TrustGroupRow {
                        id: r.get(0)?,
                        membership_epoch: r.get(1)?,
                        meta_json: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Register the first key or update metadata under that same pinned key.
    /// Identity recovery/key rotation must never be disguised as an upsert.
    pub fn pin_device_identity(
        &self,
        device_id: &str,
        public_key_pem: &str,
        meta_json: &str,
    ) -> Result<(), ReplicaStoreError> {
        if device_id.trim().is_empty() || public_key_pem.trim().is_empty() {
            return Err(ReplicaStoreError::Schema(
                "device identity and public key must not be blank".into(),
            ));
        }
        // One conditional write, rather than a racy read-then-replace. On a
        // key mismatch neither the key nor metadata changes.
        let changed = self.conn.execute(
            &format!(
                "INSERT INTO {}(device_id, public_key_pem, meta_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(device_id) DO UPDATE SET meta_json=excluded.meta_json
                 WHERE public_key_pem=excluded.public_key_pem",
                tables::DEVICE_IDENTITY
            ),
            params![device_id, public_key_pem, meta_json],
        )?;
        if changed != 1 {
            return Err(ReplicaStoreError::Schema(
                "device public key does not match its pinned identity; explicit recovery required"
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn list_device_identities(&self) -> Result<Vec<DeviceIdentityRow>, ReplicaStoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT device_id, public_key_pem, meta_json FROM {} ORDER BY device_id",
            tables::DEVICE_IDENTITY
        ))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DeviceIdentityRow {
                    device_id: r.get(0)?,
                    public_key_pem: r.get(1)?,
                    meta_json: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_message(&self, msg: &MessageRow) -> Result<(), ReplicaStoreError> {
        let existing: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT channel_id,thread_id FROM chat_messages WHERE id=?1",
                [&msg.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((channel, thread)) = existing
            && (channel != msg.conversation.channel_id()
                || thread.as_deref() != msg.conversation.thread_id())
        {
            return Err(ReplicaStoreError::Schema(
                "immutable message conversation mismatch".into(),
            ));
        }
        self.conn.execute(
            &format!(
                "INSERT INTO {}(
                    id, channel_id, author_member_id, author_nick, text, ts,
                    reply_to_message_id, target_member_ids_json, attachments_json,thread_id
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(id) DO UPDATE SET
                    text=excluded.text,
                    ts=excluded.ts,
                    reply_to_message_id=excluded.reply_to_message_id,
                    target_member_ids_json=excluded.target_member_ids_json,
                    attachments_json=excluded.attachments_json",
                "chat_messages"
            ),
            params![
                msg.id,
                msg.conversation.channel_id(),
                msg.author_member_id,
                msg.author_nick,
                msg.text,
                msg.ts,
                msg.reply_to_message_id,
                msg.target_member_ids_json,
                msg.attachments_json,
                msg.conversation.thread_id(),
            ],
        )?;
        Ok(())
    }

    pub fn messages_since(
        &self,
        conversation: Option<&ConversationRef>,
        cursor: Option<&crate::ReplicaMessageCursor>,
        limit: i64,
    ) -> Result<Vec<MessageRow>, ReplicaStoreError> {
        if !(1..=4096).contains(&limit) || cursor.is_some_and(|c| !c.ts.is_finite()) {
            return Err(ReplicaStoreError::Schema(
                "replica page requires limit 1..=4096 and a finite cursor".into(),
            ));
        }
        let timestamp = cursor.map_or(f64::NEG_INFINITY, |c| c.ts);
        let identity = cursor.map_or("", |c| c.message_id.as_str());
        let select = "SELECT id,channel_id,author_member_id,author_nick,text,ts,reply_to_message_id,target_member_ids_json,attachments_json,thread_id FROM chat_messages WHERE (ts>?1 OR (ts=?1 AND id>?2))";
        let sql = format!(
            "{select}{} ORDER BY ts,id LIMIT ?3",
            if conversation.is_some() {
                " AND channel_id=?4 AND thread_id IS ?5"
            } else {
                ""
            }
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = if let Some(scope) = conversation {
            statement
                .query_map(
                    params![
                        timestamp,
                        identity,
                        limit,
                        scope.channel_id(),
                        scope.thread_id()
                    ],
                    map_message,
                )?
                .collect::<rusqlite::Result<_>>()?
        } else {
            statement
                .query_map(params![timestamp, identity, limit], map_message)?
                .collect::<rusqlite::Result<_>>()?
        };
        Ok(rows)
    }

    pub fn message_count(&self) -> Result<i64, ReplicaStoreError> {
        let count = self
            .conn
            .query_row("SELECT COUNT(*) FROM chat_messages", [], |r| r.get(0))?;
        Ok(count)
    }
}

fn map_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        id: r.get(0)?,
        conversation: match r.get::<_, Option<String>>(9)? {
            Some(thread) => ConversationRef::thread(r.get::<_, String>(1)?, thread),
            None => ConversationRef::channel(r.get::<_, String>(1)?),
        },
        author_member_id: r.get(2)?,
        author_nick: r.get(3)?,
        text: r.get(4)?,
        ts: r.get(5)?,
        reply_to_message_id: r.get(6)?,
        target_member_ids_json: r.get(7)?,
        attachments_json: r.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn replica_message(id: &str, scope: ConversationRef, ts: f64) -> MessageRow {
        MessageRow {
            id: id.into(),
            conversation: scope,
            author_member_id: Some("human".into()),
            author_nick: "Human".into(),
            text: id.into(),
            ts,
            reply_to_message_id: None,
            target_member_ids_json: "[]".into(),
            attachments_json: "[]".into(),
        }
    }

    fn rooted_source(root: &Path) -> ReplicaStore {
        let source = ReplicaStore::open(root).unwrap();
        source
            .upsert_channel(&crate::SyncedChannel {
                channel_id: "A".into(),
                title: "A".into(),
                created_at: 1.0,
                deleted: false,
            })
            .unwrap();
        source
            .upsert_message(&replica_message(
                "first",
                ConversationRef::channel("A"),
                1.0,
            ))
            .unwrap();
        source
            .upsert_message(&replica_message("root", ConversationRef::channel("A"), 2.0))
            .unwrap();
        source
            .upsert_thread(&crate::SyncedThread {
                channel_id: "A".into(),
                thread_id: "child".into(),
                title: "Child".into(),
                root_message_id: Some("root".into()),
                status: "open".into(),
                created_at: 3.0,
                updated_at: 3.0,
            })
            .unwrap();
        source
            .upsert_message(&replica_message(
                "child-message",
                ConversationRef::thread("A", "child"),
                4.0,
            ))
            .unwrap();
        source
    }

    #[test]
    fn paginated_replica_batch_carries_omitted_root_dependencies() {
        let a = tempdir().unwrap();
        let b = tempdir().unwrap();
        let source = rooted_source(a.path());
        let destination = ReplicaStore::open(b.path()).unwrap();
        let page = source
            .sync_pull(&crate::ReplicaSyncPullRequest {
                conversation: None,
                cursor: None,
                limit: 1,
            })
            .unwrap();
        destination
            .apply_sync_pull(&page)
            .expect("a valid first page must be dependency-complete");
        assert_eq!(destination.message_count().unwrap(), 2);
        assert_eq!(
            destination.conversation_snapshots().unwrap().1[0]
                .root_message_id
                .as_deref(),
            Some("root")
        );
        assert_eq!(
            destination
                .messages_since(Some(&ConversationRef::channel("A")), None, 20)
                .unwrap()
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "root"]
        );
        destination.apply_sync_pull(&page).unwrap();
        assert_eq!(destination.message_count().unwrap(), 2);
        assert_eq!(
            page.next_cursor.as_ref().unwrap().message_id,
            "first",
            "dependency timestamps must not advance the page cursor"
        );
        let second = source
            .sync_pull(&crate::ReplicaSyncPullRequest {
                conversation: None,
                cursor: page.next_cursor,
                limit: 1,
            })
            .unwrap();
        assert_eq!(second.messages[0].id, "root");
        destination.apply_sync_pull(&second).unwrap();
        let third = source
            .sync_pull(&crate::ReplicaSyncPullRequest {
                conversation: None,
                cursor: second.next_cursor,
                limit: 1,
            })
            .unwrap();
        assert_eq!(third.messages[0].id, "child-message");
        destination.apply_sync_pull(&third).unwrap();
        assert_eq!(destination.message_count().unwrap(), 3);
        assert!(
            !destination
                .conn
                .prepare("PRAGMA foreign_key_check")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }

    #[test]
    fn child_only_replica_batch_keeps_its_root_in_the_main_stream() {
        let a = tempdir().unwrap();
        let b = tempdir().unwrap();
        let source = rooted_source(a.path());
        let destination = ReplicaStore::open(b.path()).unwrap();
        let child = ConversationRef::thread("A", "child");
        let page = source
            .sync_pull(&crate::ReplicaSyncPullRequest {
                conversation: Some(child.clone()),
                cursor: None,
                limit: 1,
            })
            .unwrap();
        assert!(page.messages.iter().all(|m| m.conversation == child));
        assert_eq!(page.root_messages.len(), 1);
        assert_eq!(
            page.root_messages[0].conversation,
            ConversationRef::channel("A")
        );
        assert_eq!(page.root_messages[0].id, "root");
        destination
            .apply_sync_pull(&page)
            .expect("scoped child page must carry its exact parent root");
        assert_eq!(
            destination
                .messages_since(Some(&child), None, 20)
                .unwrap()
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["child-message"]
        );
        assert_eq!(
            destination
                .messages_since(Some(&ConversationRef::channel("A")), None, 20)
                .unwrap()
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["root"]
        );
        assert_eq!(destination.message_count().unwrap(), 2);
    }

    #[test]
    fn equal_timestamp_replica_pages_never_skip_or_repeat_an_identity() {
        let a = tempdir().unwrap();
        let source = rooted_source(a.path());
        for id in ["tie-a", "tie-b", "tie-c"] {
            source
                .upsert_message(&replica_message(id, ConversationRef::channel("A"), 8.0))
                .unwrap();
        }
        for scope in [None, Some(ConversationRef::channel("A"))] {
            let mut cursor = Some(crate::ReplicaMessageCursor {
                ts: 7.0,
                message_id: String::new(),
            });
            let mut ids = Vec::new();
            loop {
                let page = source
                    .sync_pull(&crate::ReplicaSyncPullRequest {
                        conversation: scope.clone(),
                        cursor,
                        limit: 1,
                    })
                    .unwrap();
                let Some(row) = page.messages.first() else {
                    break;
                };
                cursor = page.next_cursor;
                ids.push(row.id.clone());
                assert!(
                    ids.len() <= 3,
                    "pagination must terminate without repetition"
                );
            }
            assert_eq!(ids, vec!["tie-a", "tie-b", "tie-c"]);
        }
    }

    #[test]
    fn opens_and_migrates_phase0() {
        let dir = tempdir().unwrap();
        let store = ReplicaStore::open(dir.path()).unwrap();
        assert!(store.path().ends_with("mesh/replica.sqlite3"));
        store
            .upsert_trust_group("tg-1", 1, "{\"roles\":[\"controller\"]}")
            .unwrap();
        let tg = store.get_trust_group("tg-1").unwrap().unwrap();
        assert_eq!(tg.membership_epoch, 1);
        store.pin_device_identity("dev-1", "pem", "{}").unwrap();
        assert_eq!(store.list_device_identities().unwrap().len(), 1);
    }

    #[test]
    fn registered_device_key_cannot_be_replaced_by_pairing_replay() {
        let dir = tempdir().unwrap();
        let store = ReplicaStore::open(dir.path()).unwrap();
        store
            .pin_device_identity(
                "paired-node",
                "original-public-key",
                r#"{"name":"original"}"#,
            )
            .unwrap();
        store
            .pin_device_identity(
                "paired-node",
                "original-public-key",
                r#"{"name":"updated"}"#,
            )
            .unwrap();
        assert!(
            store
                .pin_device_identity(
                    "paired-node",
                    "replacement-public-key",
                    r#"{"name":"forged"}"#
                )
                .is_err()
        );
        drop(store);
        let reopened = ReplicaStore::open(dir.path()).unwrap();
        assert_eq!(
            reopened.list_device_identities().unwrap(),
            vec![DeviceIdentityRow {
                device_id: "paired-node".into(),
                public_key_pem: "original-public-key".into(),
                meta_json: r#"{"name":"updated"}"#.into(),
            }]
        );
    }

    #[test]
    fn concurrent_device_registration_has_one_key_winner_without_metadata_overwrite() {
        let dir = tempdir().unwrap();
        // Finish migration before racing two independent SQLite connections.
        drop(ReplicaStore::open(dir.path()).unwrap());
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let results = std::thread::scope(|scope| {
            let threads: Vec<_> = ["key-one", "key-two"]
                .into_iter()
                .map(|key| {
                    let barrier = barrier.clone();
                    let root = dir.path();
                    scope.spawn(move || {
                        let store = ReplicaStore::open(root).unwrap();
                        barrier.wait();
                        (
                            key,
                            store
                                .pin_device_identity(
                                    "one-machine",
                                    key,
                                    &format!(r#"{{"keyOwner":"{key}"}}"#),
                                )
                                .map_err(|error| error.to_string()),
                        )
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            results.iter().filter(|(_, result)| result.is_ok()).count(),
            1
        );
        let winner = results.iter().find(|(_, result)| result.is_ok()).unwrap().0;
        let error = results
            .iter()
            .find_map(|(_, result)| result.as_ref().err())
            .unwrap();
        assert!(
            error.contains("does not match its pinned identity"),
            "{error}"
        );
        let store = ReplicaStore::open(dir.path()).unwrap();
        let registered = store.list_device_identities().unwrap();
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].public_key_pem, winner);
        assert_eq!(
            registered[0].meta_json,
            format!(r#"{{"keyOwner":"{winner}"}}"#)
        );
        for (id, key) in [("", "key"), ("node", " ")] {
            assert!(store.pin_device_identity(id, key, "{}").is_err());
        }
        assert_eq!(store.list_device_identities().unwrap(), registered);
    }

    #[test]
    fn message_sync_helpers() {
        let dir = tempdir().unwrap();
        let store = ReplicaStore::open(dir.path()).unwrap();
        store
            .upsert_channel(&crate::SyncedChannel {
                channel_id: "r1".into(),
                title: "Channel".into(),
                created_at: 1.0,
                deleted: false,
            })
            .unwrap();
        store
            .upsert_message(&MessageRow {
                id: "m1".into(),
                conversation: ConversationRef::channel("r1"),
                author_member_id: Some("a".into()),
                author_nick: "alice".into(),
                text: "hi".into(),
                ts: 10.0,
                reply_to_message_id: None,
                target_member_ids_json: "[]".into(),
                attachments_json: "[]".into(),
            })
            .unwrap();
        let got = store
            .messages_since(Some(&ConversationRef::channel("r1")), None, 10)
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "hi");
    }
}
