//! Shared SQLite connection, owner membership and store path selection.
//! Canonical operations live in chat_store; no group message/CLI adapter lives here.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use pharos_store_schema::paths;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::error::ChatError;
use crate::reply::REPLY_ONCE_SCOPE_LOCAL;

pub(crate) const HOSTED_SCHEMA: &str = "CREATE TABLE hosted_tenant_metadata (tenant_id TEXT PRIMARY KEY NOT NULL) STRICT; CREATE TABLE hosted_actors (member_key TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, actor_id TEXT NOT NULL, owner_principal_id TEXT NOT NULL, membership_instance TEXT NOT NULL, session_ref TEXT) STRICT; CREATE TABLE hosted_message_authors (message_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_messages(id),member_key TEXT NOT NULL REFERENCES hosted_actors(member_key),session_ref TEXT) STRICT; CREATE TABLE hosted_roles (channel_id TEXT NOT NULL REFERENCES channels(id), member_key TEXT NOT NULL REFERENCES hosted_actors(member_key), role TEXT NOT NULL, PRIMARY KEY(channel_id,member_key)) STRICT; CREATE TABLE hosted_channel_owners (channel_id TEXT PRIMARY KEY NOT NULL REFERENCES channels(id), member_id TEXT NOT NULL) STRICT; CREATE TABLE hosted_tasks (thread_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_threads(id),channel_id TEXT NOT NULL REFERENCES channels(id),objective TEXT NOT NULL,state TEXT NOT NULL,revision INTEGER NOT NULL,result TEXT,review_policy TEXT NOT NULL) STRICT; CREATE TABLE hosted_grants (id TEXT NOT NULL,node_id TEXT NOT NULL,owner_principal TEXT NOT NULL,member_key TEXT NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),session_ref TEXT NOT NULL,project_ref TEXT,expires INTEGER NOT NULL,revision INTEGER NOT NULL,enabled INTEGER NOT NULL,PRIMARY KEY(node_id,id)) STRICT; CREATE TABLE hosted_attempts (operation_id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),channel_id TEXT NOT NULL REFERENCES channels(id),node_id TEXT NOT NULL,grant_id TEXT NOT NULL,grant_revision INTEGER NOT NULL,session_ref TEXT NOT NULL,project_ref TEXT,state TEXT NOT NULL,lease_epoch INTEGER NOT NULL,lease_expires INTEGER NOT NULL,result TEXT) STRICT; CREATE TABLE hosted_operations (actor TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,result_id TEXT NOT NULL,PRIMARY KEY(actor,key)) STRICT; CREATE TABLE hosted_reviews (id TEXT PRIMARY KEY NOT NULL,thread_id TEXT NOT NULL REFERENCES hosted_tasks(thread_id),revision INTEGER NOT NULL,result_digest TEXT NOT NULL,actor TEXT NOT NULL,approved INTEGER NOT NULL) STRICT; CREATE TABLE hosted_outbox_cursors (channel_id TEXT NOT NULL REFERENCES channels(id), consumer_key TEXT NOT NULL, sequence INTEGER NOT NULL, PRIMARY KEY(channel_id,consumer_key)) STRICT; CREATE TABLE hosted_outbox (sequence INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT NOT NULL, event_kind TEXT NOT NULL, entity_id TEXT NOT NULL, origin_actor TEXT, created_at REAL NOT NULL, UNIQUE(event_kind,entity_id)) STRICT;";
pub(crate) const HOSTED_V5_SCHEMA: &str = "CREATE TABLE hosted_grant_desktop (node_id TEXT NOT NULL, grant_id TEXT NOT NULL, PRIMARY KEY(node_id,grant_id), FOREIGN KEY(node_id,grant_id) REFERENCES hosted_grants(node_id,id) ON DELETE CASCADE) STRICT;";

/// Default human member ID automatically seeded in every Channel.
pub const DEFAULT_HUMAN_MEMBER_ID: &str = "human";
/// Default display nick for the human participant when none is already stored.
pub const DEFAULT_HUMAN_NICK: &str = "Human";

/// Resolve the replica DB path for a Host or mesh `--data-dir`.
///
/// CLI convention (Swift parity): `--data-dir` points at the mesh directory
/// and the DB is `replica.sqlite3` inside it. Host data-dir uses
/// `mesh/replica.sqlite3`.
pub fn resolve_db_path(data_dir: &Path) -> PathBuf {
    let direct = data_dir.join(paths::REPLICA_DB);
    let nested = data_dir.join(paths::MESH_DIR).join(paths::REPLICA_DB);
    if direct.exists() {
        return direct;
    }
    if nested.exists() {
        return nested;
    }
    if data_dir.join(paths::MESH_DIR).is_dir() || data_dir.join(paths::RUNTIME_DIR).is_dir() {
        nested
    } else {
        direct
    }
}

pub fn open_chat_db(data_dir: &Path) -> Result<SqliteChatStore, ChatError> {
    let path = resolve_db_path(data_dir);
    SqliteChatStore::open(&path)
}

pub struct SqliteChatStore {
    conn: Mutex<Connection>,
    /// Trust-group / scope id for replyOnce hashing. S3 may replace with real UUID.
    pub(crate) scope_id: String,
}

impl SqliteChatStore {
    pub fn open(path: &Path) -> Result<Self, ChatError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ChatError::Store(format!("create db dir: {e}")))?;
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Mutex::new(conn),
            scope_id: REPLY_ONCE_SCOPE_LOCAL.to_string(),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Initialize a fresh hosted tenant database. This is an explicit operator
    /// action; opening an existing tenant never runs a migration.
    pub fn initialize_tenant(path: &Path, tenant: &str) -> Result<Self, ChatError> {
        if !path.is_absolute() || tenant.is_empty() {
            return Err(ChatError::Store("invalid tenant database identity".into()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .map_err(|e| ChatError::Store(format!("reserve tenant database: {e}")))?;
        }
        #[cfg(windows)]
        pharos_platform::create_private_file(path)
            .map_err(|e| ChatError::Store(format!("reserve tenant database: {e}")))?;
        let mut conn =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        pharos_store_schema::migrate_chat_v3(&mut conn)?;
        let tx = conn.transaction()?;
        tx.pragma_update(None, "application_id", 0x50484348_i64)?;
        tx.pragma_update(None, "user_version", 5_i64)?;
        tx.execute_batch(HOSTED_SCHEMA)?;
        tx.execute_batch(HOSTED_V5_SCHEMA)?;
        tx.execute_batch(crate::human_requests::SCHEMA)?;
        tx.execute_batch(crate::guest_channel::SCHEMA)?;
        tx.execute_batch(crate::guest_discovery_fair::SCHEMA)?;
        tx.execute_batch(crate::human_requests::V4_SCHEMA)?;
        tx.execute("INSERT INTO hosted_tenant_metadata VALUES (?1)", [tenant])?;
        tx.commit()?;
        drop(conn);
        Self::open_tenant(path, tenant)
    }
    /// Open an explicitly initialized tenant database without mutating its schema.
    pub fn open_tenant(path: &Path, tenant: &str) -> Result<Self, ChatError> {
        match Self::open_tenant_version(path, tenant, 5) {
            Ok(store) => Ok(store),
            Err(_) => {
                let store = Self::open_tenant_version(path, tenant, 4)?;
                store.lock()?.execute_batch("CREATE TEMP TABLE hosted_grant_desktop (node_id TEXT NOT NULL, grant_id TEXT NOT NULL, PRIMARY KEY(node_id,grant_id)) STRICT;")?;
                Ok(store)
            }
        }
    }
    /// Explicit offline migration; validates the entire v1 schema and identity first.
    #[cfg(test)]
    fn migrate_tenant_v1_to_v2(path: &Path, tenant: &str) -> Result<(), ChatError> {
        let store = Self::open_tenant_version(path, tenant, 1)?;
        let mut conn = store.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(crate::human_requests::SCHEMA)?;
        tx.pragma_update(None, "user_version", 2_i64)?;
        tx.commit()?;
        Ok(())
    }
    fn open_tenant_version(
        path: &Path,
        tenant: &str,
        expected_version: i64,
    ) -> Result<Self, ChatError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::symlink_metadata(path)
                .map_err(|e| ChatError::Store(format!("tenant database: {e}")))?;
            if !path.is_absolute()
                || !meta.file_type().is_file()
                || meta.permissions().mode() & 0o077 != 0
            {
                return Err(ChatError::Store(
                    "invalid tenant database permissions".into(),
                ));
            }
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut n = path.as_os_str().to_os_string();
                n.push(suffix);
                match std::fs::symlink_metadata(PathBuf::from(n)) {
                    Ok(m) if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 => {
                        return Err(ChatError::Store("invalid tenant database sidecar".into()));
                    }
                    Ok(_) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(ChatError::Store(e.to_string())),
                }
            }
        }
        #[cfg(windows)]
        {
            if !path.is_absolute() {
                return Err(ChatError::Store(
                    "invalid tenant database permissions".into(),
                ));
            }
            pharos_platform::open_private_file(path)
                .map_err(|e| ChatError::Store(format!("tenant database: {e}")))?;
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut n = path.as_os_str().to_os_string();
                n.push(suffix);
                match pharos_platform::open_private_file(Path::new(&n)) {
                    Ok(_) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => {
                        return Err(ChatError::Store(format!(
                            "invalid tenant database sidecar: {e}"
                        )));
                    }
                }
            }
        }
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let app: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let actual: Vec<String> = conn
            .prepare("SELECT tenant_id FROM hosted_tenant_metadata")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let chat_version: Option<(u32, String)> = conn
            .query_row(
                "SELECT schema_version,contracts_version FROM chat_schema_meta WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if app != 0x50484348
            || version != expected_version
            || actual != [tenant]
            || chat_version
                != Some((
                    pharos_store_schema::CHAT_SCHEMA_VERSION,
                    pharos_store_schema::CHAT_CONTRACTS_VERSION.into(),
                ))
        {
            return Err(ChatError::Store(
                "unsupported or foreign tenant database".into(),
            ));
        }
        // Compare the complete SQL schema with a fresh in-memory reference.
        // This detects missing/extra tables and triggers without migrating disk.
        let mut expected = Connection::open_in_memory()?;
        pharos_store_schema::migrate_chat_v3(&mut expected)?;
        expected.execute_batch(HOSTED_SCHEMA)?;
        if expected_version >= 2 {
            expected.execute_batch(crate::human_requests::SCHEMA)?;
        }
        if expected_version >= 3 {
            expected.execute_batch(crate::guest_channel::SCHEMA)?;
            expected.execute_batch(crate::guest_discovery_fair::SCHEMA)?;
        }
        if expected_version >= 4 {
            expected.execute_batch(crate::human_requests::V4_SCHEMA)?;
            let has_files_memory: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='channel_files')",
                [],
                |r| r.get(0),
            )?;
            if has_files_memory {
                expected.execute_batch(pharos_store_schema::FILES_MEMORY_DDL)?;
            }
        }
        if expected_version >= 5 {
            expected.execute_batch(HOSTED_V5_SCHEMA)?;
        }
        fn schema(c: &Connection) -> Result<Vec<(String, String, String)>, ChatError> {
            let mut q=c.prepare("SELECT type,name,coalesce(sql,'') FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }
        if schema(&conn)? != schema(&expected)? {
            return Err(ChatError::Store("unsupported tenant schema".into()));
        }
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self {
            conn: Mutex::new(conn),
            scope_id: format!("tenant:{tenant}"),
        })
    }

    pub fn open_in_memory() -> Result<Self, ChatError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Mutex::new(conn),
            scope_id: REPLY_ONCE_SCOPE_LOCAL.to_string(),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn with_scope(mut self, scope_id: impl Into<String>) -> Self {
        self.scope_id = scope_id.into();
        self
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, Connection>, ChatError> {
        self.conn
            .lock()
            .map_err(|_| ChatError::Store("db lock poisoned".into()))
    }

    pub fn with_files_connection<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, ChatError>,
    ) -> Result<T, ChatError> {
        let mut conn = self.lock()?;
        f(&mut conn)
    }

    fn migrate(&self) -> Result<(), ChatError> {
        pharos_store_schema::migrate_chat_v3(&mut *self.lock()?)?;
        Ok(())
    }

    pub(crate) fn ensure_human_in_room(conn: &Connection, room_id: &str) -> Result<(), ChatError> {
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT id, deleted FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2",
                params![room_id, DEFAULT_HUMAN_MEMBER_ID],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((id, deleted)) if deleted != 0 => {
                conn.execute(
                    "UPDATE channel_memberships SET deleted = 0, kind = COALESCE(kind, 'human') WHERE id = ?1",
                    params![id],
                )?;
            }
            Some(_) => {}
            None => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO channel_memberships (id, channel_id, member_id, nick, kind, deleted)
                     VALUES (?1, ?2, ?3, ?4, 'human', 0)",
                    params![id, room_id, DEFAULT_HUMAN_MEMBER_ID, DEFAULT_HUMAN_NICK],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn member_nick(
        conn: &Connection,
        room_id: &str,
        member_id: &str,
    ) -> Result<String, ChatError> {
        conn.query_row(
            "SELECT nick FROM channel_memberships WHERE channel_id = ?1 AND member_id = ?2 AND deleted = 0",
            params![room_id, member_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| ChatError::MemberNotFound(member_id.to_string()))
    }
}

pub(crate) fn unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ChatService, ConversationRef, MemberSessionTarget, ReplyChatMessageRequest,
        SendChatMessageRequest, SenderIdentity,
    };

    fn fixture() -> (SqliteChatStore, ConversationRef) {
        let store = SqliteChatStore::open_in_memory().unwrap();
        let c = store
            .create_channel("canonical", &[], &["agent".into()], "fixture")
            .unwrap();
        let scope = ConversationRef::channel(c.channel_id);
        store
            .bind_chat_member(
                &scope,
                "agent",
                &MemberSessionTarget {
                    host_id: "local".into(),
                    provider: "simulated".into(),
                    session_id: "session".into(),
                },
            )
            .unwrap();
        (store, scope)
    }
    fn request(text: &str, targets: &[&str]) -> SendChatMessageRequest {
        SendChatMessageRequest {
            text: text.into(),
            target_member_ids: targets.iter().map(|v| (*v).into()).collect(),
            reply_to_message_id: None,
            idempotency_key: None,
        }
    }
    fn human() -> SenderIdentity {
        SenderIdentity {
            member_id: "human".into(),
            nick: "Human".into(),
        }
    }

    #[test]
    fn canonical_reply_once_retains_id_text_and_one_sql_row() {
        let (store, scope) = fixture();
        let original = store
            .send_message(&scope, &human(), request("original", &["agent"]))
            .unwrap();
        let reply = ReplyChatMessageRequest {
            as_member: "agent".into(),
            text: "ack".into(),
            message_id: Some(original.id.clone()),
            target_member_ids: vec![],
            idempotency_key: None,
        };
        let first = store.reply_once(&scope, reply.clone()).unwrap();
        assert_eq!(
            store.reply_once(&scope, reply.clone()).unwrap().id,
            first.id
        );
        assert_eq!(
            first.id,
            crate::reply_once_id("local", scope.channel_id(), "agent", &original.id)
        );
        let mut changed = reply;
        changed.text = "must not replace".into();
        assert!(store.reply_once(&scope, changed).is_err());
        let conn = store.lock().unwrap();
        let (count, text): (i64, String) = conn
            .query_row(
                "SELECT count(*),text FROM chat_messages WHERE id=?1",
                [&first.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, text), (1, "ack".into()));
    }

    #[test]
    fn canonical_history_pages_and_literal_mentions_never_choose_targets() {
        let (store, scope) = fixture();
        let first = store
            .send_message(&scope, &human(), request("@agent @all literal text", &[]))
            .unwrap();
        assert!(first.target_member_ids.is_empty());
        assert!(
            store
                .chat_deliveries(&scope, Some(&first.id))
                .unwrap()
                .is_empty()
        );
        let second = store
            .send_message(&scope, &human(), request("explicit", &["agent"]))
            .unwrap();
        let page = store
            .list_messages(&scope, Some(1), Some(&first.id))
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, second.id);
        assert_eq!(page[0].target_member_ids, vec!["agent"]);
        assert_eq!(
            store
                .chat_deliveries(&scope, Some(&second.id))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn channel_retry_and_human_send_keep_one_owner_membership() {
        let store = SqliteChatStore::open_in_memory().unwrap();
        let members = vec!["human".into(), "agent".into()];
        let first = store
            .create_channel("owner", &[], &members, "same")
            .unwrap();
        assert_eq!(
            store
                .create_channel("owner", &[], &members, "same")
                .unwrap()
                .channel_id,
            first.channel_id
        );
        let scope = ConversationRef::channel(first.channel_id);
        store
            .send_message(&scope, &human(), request("owner marker", &[]))
            .unwrap();
        let conn = store.lock().unwrap();
        let count: i64 = conn.query_row("SELECT count(*) FROM channel_memberships WHERE channel_id=?1 AND member_id='human' AND deleted=0", [scope.channel_id()], |r|r.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn reply_without_an_explicit_origin_or_retry_key_does_not_guess_from_history() {
        let (store, scope) = fixture();
        store
            .send_message(&scope, &human(), request("directed", &["agent"]))
            .unwrap();
        assert!(
            store
                .reply_once(
                    &scope,
                    ReplyChatMessageRequest {
                        as_member: "agent".into(),
                        text: "no guessed origin".into(),
                        message_id: None,
                        target_member_ids: vec![],
                        idempotency_key: None
                    }
                )
                .is_err()
        );
        assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 1);
    }
}

#[cfg(all(test, windows))]
mod windows_tenant_tests {
    use super::*;

    #[test]
    fn tenant_database_is_private_and_reopens_only_for_its_tenant() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        pharos_platform::create_private_dir(&root).unwrap();
        let db = root.join("tenant.sqlite3");
        let store = SqliteChatStore::initialize_tenant(&db, "tenant-a").unwrap();
        drop(store);
        pharos_platform::open_private_file(&db).unwrap();
        assert!(SqliteChatStore::initialize_tenant(&db, "tenant-a").is_err());
        assert!(SqliteChatStore::open_tenant(&db, "tenant-b").is_err());
        assert!(SqliteChatStore::open_tenant(&db, "tenant-a").is_ok());
    }
}

#[cfg(all(test, unix))]
mod hosted_open_tests {
    use super::*;
    #[test]
    fn hosted_actors_are_scoped_and_outbox_is_atomic() {
        use crate::{ChatActor, ChatActorKind};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-actors-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let db = dir.join("chat.db");
        let s = SqliteChatStore::initialize_tenant(&db, "tenant-a").unwrap();
        let user = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "user".into(),
            owner_principal_id: "user".into(),
            membership_instance: "membership-1".into(),
            session_ref: None,
        };
        let agent = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: "agent".into(),
            owner_principal_id: "user".into(),
            membership_instance: "membership-1".into(),
            session_ref: Some("opaque".into()),
        };
        let rejoined = ChatActor {
            membership_instance: "membership-2".into(),
            ..user.clone()
        };
        let channel = s.hosted_create_channel(&user, "channel", "key").unwrap();
        assert_eq!(
            s.hosted_create_channel(&user, "channel", "key")
                .unwrap()
                .channel_id,
            channel.channel_id
        );
        assert!(s.hosted_threads(&rejoined, &channel.channel_id).is_err());
        assert!(s.hosted_threads(&agent, &channel.channel_id).is_err());
        s.hosted_set_member(&user, &channel.channel_id, &agent, "member", true)
            .unwrap();
        let thread = s
            .hosted_create_thread(&user, &channel.channel_id, "thread", "thread-key")
            .unwrap();
        let m = s
            .hosted_send(
                &user,
                &channel.channel_id,
                &thread.thread_id,
                "hello",
                "message-key",
            )
            .unwrap();
        assert_eq!(
            s.hosted_send(
                &user,
                &channel.channel_id,
                &thread.thread_id,
                "hello",
                "message-key"
            )
            .unwrap()
            .id,
            m.id
        );
        assert!(
            s.hosted_send(
                &rejoined,
                &channel.channel_id,
                &thread.thread_id,
                "bad",
                "bad-key"
            )
            .is_err()
        );
        let c = s.lock().unwrap();
        let count: i64 = c
            .query_row("SELECT count(*) FROM hosted_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3);
        drop(c);
        let agent_thread = s
            .hosted_create_thread(&agent, &channel.channel_id, "agent task", "agent-thread")
            .unwrap();
        assert!(
            s.hosted_create_task(
                &agent,
                &channel.channel_id,
                &agent_thread.thread_id,
                "agent-no-review",
                "work",
                "none"
            )
            .is_err()
        );
        s.hosted_create_task(
            &agent,
            &channel.channel_id,
            &agent_thread.thread_id,
            "agent-task",
            "work",
            "required",
        )
        .unwrap();
        assert!(
            !s.hosted_pending_events(&agent, &channel.channel_id, 100)
                .unwrap()
                .iter()
                .any(|e| e.kind == "task_created"
                    && e.entity_id.starts_with(&agent_thread.thread_id))
        );
        let agent_message = s
            .hosted_send(
                &agent,
                &channel.channel_id,
                &thread.thread_id,
                "agent reply",
                "agent-msg",
            )
            .unwrap();
        let agent_events = s
            .hosted_pending_events(&agent, &channel.channel_id, 100)
            .unwrap();
        assert!(
            !agent_events
                .iter()
                .any(|e| e.entity_id == format!("{}:{}", thread.thread_id, agent_message.id))
        );
        let user_events = s
            .hosted_pending_events(&user, &channel.channel_id, 100)
            .unwrap();
        assert!(
            user_events
                .iter()
                .any(|e| e.entity_id == format!("{}:{}", thread.thread_id, agent_message.id))
        );
        assert!(
            s.hosted_ack_event(&agent, &channel.channel_id, agent_events[1].sequence)
                .is_err()
        );
        s.hosted_ack_event(&agent, &channel.channel_id, agent_events[0].sequence)
            .unwrap();
        s.hosted_ack_event(&agent, &channel.channel_id, agent_events[0].sequence)
            .unwrap();
        assert_ne!(
            s.hosted_pending_events(&agent, &channel.channel_id, 100)
                .unwrap()[0]
                .sequence,
            agent_events[0].sequence
        );
        assert_eq!(
            s.hosted_pending_events(&user, &channel.channel_id, 100)
                .unwrap(),
            user_events
        );
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn task_result_and_review_use_shared_chat_transaction() {
        use crate::{ChatActor, ChatActorKind, HostedGrant};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-task-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let db = dir.join("chat.db");
        let s = SqliteChatStore::initialize_tenant(&db, "tenant-a").unwrap();
        let a = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "user".into(),
            owner_principal_id: "user".into(),
            membership_instance: "member".into(),
            session_ref: None,
        };
        let channel = s.hosted_create_channel(&a, "channel", "c").unwrap();
        let th = s
            .hosted_create_thread(&a, &channel.channel_id, "thread", "t")
            .unwrap();
        let task = s
            .hosted_create_task(
                &a,
                &channel.channel_id,
                &th.thread_id,
                "task",
                "do work",
                "required",
            )
            .unwrap();
        let expiry = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 1000;
        let grant = HostedGrant {
            id: "grant".into(),
            node_id: "node".into(),
            owner_principal: "user".into(),
            member_key: a.member_key(),
            channel_id: channel.channel_id.clone(),
            session_ref: "opaque".into(),
            project_ref: None,
            allowed_operations: vec!["session.send".into()],
            expires: expiry,
            revision: 1,
            enabled: true,
        };
        s.hosted_publish_grant(&a, &grant).unwrap();
        let other = s.hosted_create_channel(&a, "other", "other").unwrap();
        assert!(
            s.hosted_dispatch(
                &a,
                &other.channel_id,
                &th.thread_id,
                "bad",
                "node",
                "grant",
                task.revision
            )
            .is_err()
        );
        let op = s
            .hosted_dispatch(
                &a,
                &channel.channel_id,
                &th.thread_id,
                "dispatch",
                "node",
                "grant",
                task.revision,
            )
            .unwrap();
        assert_eq!(
            s.hosted_dispatch(
                &a,
                &channel.channel_id,
                &th.thread_id,
                "dispatch",
                "node",
                "grant",
                task.revision
            )
            .unwrap(),
            op
        );
        let cmd = s.hosted_claim("node", &a).unwrap().unwrap();
        assert!(
            s.hosted_receipt("node", &a, &op, cmd.lease_epoch + 1, "started", None)
                .is_err()
        );
        s.hosted_receipt("node", &a, &op, cmd.lease_epoch, "started", None)
            .unwrap();
        s.hosted_receipt(
            "node",
            &a,
            &op,
            cmd.lease_epoch,
            "completed",
            Some("result"),
        )
        .unwrap();
        s.hosted_receipt(
            "node",
            &a,
            &op,
            cmd.lease_epoch,
            "completed",
            Some("result"),
        )
        .unwrap();
        let agent = ChatActor {
            kind: ChatActorKind::Agent,
            actor_id: "review-agent".into(),
            owner_principal_id: "user".into(),
            membership_instance: "member".into(),
            session_ref: None,
        };
        s.hosted_set_member(&a, &channel.channel_id, &agent, "reviewer", true)
            .unwrap();
        let done = s
            .hosted_task(&a, &channel.channel_id, &th.thread_id)
            .unwrap();
        assert!(
            s.hosted_review(
                &agent,
                &channel.channel_id,
                &th.thread_id,
                done.revision,
                &done.result_digest().unwrap(),
                true
            )
            .is_err()
        );
        assert_eq!(done.state, "awaiting_review");
        assert!(
            s.hosted_review(
                &a,
                &channel.channel_id,
                &th.thread_id,
                done.revision - 1,
                &done.result_digest().unwrap(),
                true
            )
            .is_err()
        );
        s.hosted_review(
            &a,
            &channel.channel_id,
            &th.thread_id,
            done.revision,
            &done.result_digest().unwrap(),
            true,
        )
        .unwrap();
        let review = s
            .hosted_review_record(
                &agent,
                &channel.channel_id,
                &th.thread_id,
                done.revision,
                &done.result_digest().unwrap(),
            )
            .unwrap();
        assert!(review.approved);
        assert_eq!(review.actor_id, "user");
        assert!(
            s.hosted_review_record(
                &agent,
                &channel.channel_id,
                &th.thread_id,
                done.revision,
                "wrong"
            )
            .is_err()
        );
        s.hosted_review(
            &a,
            &channel.channel_id,
            &th.thread_id,
            done.revision,
            &done.result_digest().unwrap(),
            true,
        )
        .unwrap();
        assert!(
            s.hosted_review(
                &a,
                &channel.channel_id,
                &th.thread_id,
                done.revision,
                &done.result_digest().unwrap(),
                false
            )
            .is_err()
        );
        let th2 = s
            .hosted_create_thread(&a, &channel.channel_id, "second", "thread2")
            .unwrap();
        s.hosted_create_task(
            &a,
            &channel.channel_id,
            &th2.thread_id,
            "task2",
            "another",
            "required",
        )
        .unwrap();
        let op2 = s
            .hosted_dispatch(
                &a,
                &channel.channel_id,
                &th2.thread_id,
                "dispatch2",
                "node",
                "grant",
                1,
            )
            .unwrap();
        let cmd2 = s.hosted_claim("node", &a).unwrap().unwrap();
        s.hosted_receipt("node", &a, &op2, cmd2.lease_epoch, "started", None)
            .unwrap();
        {
            let c = s.lock().unwrap();
            c.execute(
                "UPDATE hosted_attempts SET lease_expires=0 WHERE operation_id=?1",
                [&op2],
            )
            .unwrap();
        }
        assert_eq!(
            s.hosted_task(&a, &channel.channel_id, &th2.thread_id)
                .unwrap()
                .state,
            "uncertain"
        );
        assert!(
            s.hosted_receipt(
                "node",
                &a,
                &op2,
                cmd2.lease_epoch - 1,
                "completed",
                Some("late")
            )
            .is_err()
        );
        s.hosted_receipt(
            "node",
            &a,
            &op2,
            cmd2.lease_epoch,
            "uncertain",
            Some("outcome_unknown"),
        )
        .unwrap();
        s.hosted_receipt(
            "node",
            &a,
            &op2,
            cmd2.lease_epoch,
            "uncertain",
            Some("outcome_unknown"),
        )
        .unwrap();
        assert!(
            s.hosted_receipt(
                "node",
                &a,
                &op2,
                cmd2.lease_epoch,
                "uncertain",
                Some("different")
            )
            .is_err()
        );
        {
            let c = s.lock().unwrap();
            let reason: String = c
                .query_row(
                    "SELECT result FROM hosted_attempts WHERE operation_id=?1",
                    [&op2],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(reason, "outcome_unknown");
        }
        assert!(s.hosted_claim("node", &a).unwrap().is_none());
        // A queued operation for the same Node and Session remains fenced by
        // op2's unknown outcome, even though its lease has expired.
        let fenced = s.hosted_create_thread(&a, &channel.channel_id, "fenced", "fenced-thread").unwrap();
        s.hosted_create_task(&a, &channel.channel_id, &fenced.thread_id, "fenced-task", "wait", "required").unwrap();
        let fenced_op = s.hosted_dispatch(&a, &channel.channel_id, &fenced.thread_id, "fenced-dispatch", "node", "grant", 1).unwrap();
        assert!(s.hosted_claim("node", &a).unwrap().is_none());
        assert_eq!(s.hosted_task(&a, &channel.channel_id, &fenced.thread_id).unwrap().state, "queued");
        assert_eq!(s.hosted_cancel(&a, &channel.channel_id, &fenced.thread_id, 2).unwrap().state, "cancelled");
        assert!(s.hosted_receipt("node", &a, &fenced_op, 1, "started", None).is_err());
        // Cancellation scenarios use an independent Node and fresh grant.
        let cancel_grant = HostedGrant { id: "cancel-grant".into(), node_id: "cancel-node".into(), session_ref: "cancel-session".into(), ..grant.clone() };
        s.hosted_publish_grant(&a, &cancel_grant).unwrap();
        let th3 = s
            .hosted_create_thread(&a, &channel.channel_id, "cancel", "thread3")
            .unwrap();
        s.hosted_create_task(
            &a,
            &channel.channel_id,
            &th3.thread_id,
            "task3",
            "cancel me",
            "required",
        )
        .unwrap();
        let op3 = s
            .hosted_dispatch(
                &a,
                &channel.channel_id,
                &th3.thread_id,
                "dispatch3",
                "cancel-node",
                "cancel-grant",
                1,
            )
            .unwrap();
        let cmd3 = s.hosted_claim("cancel-node", &a).unwrap().unwrap();
        let cancelled = s
            .hosted_cancel(&a, &channel.channel_id, &th3.thread_id, 2)
            .unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert!(
            s.hosted_receipt("cancel-node", &a, &op3, cmd3.lease_epoch, "started", None)
                .is_err()
        );
        let th4 = s
            .hosted_create_thread(&a, &channel.channel_id, "cancel running", "thread4")
            .unwrap();
        s.hosted_create_task(
            &a,
            &channel.channel_id,
            &th4.thread_id,
            "task4",
            "cancel running",
            "required",
        )
        .unwrap();
        let op4 = s
            .hosted_dispatch(
                &a,
                &channel.channel_id,
                &th4.thread_id,
                "dispatch4",
                "cancel-node",
                "cancel-grant",
                1,
            )
            .unwrap();
        let cmd4 = s.hosted_claim("cancel-node", &a).unwrap().unwrap();
        s.hosted_receipt("cancel-node", &a, &op4, cmd4.lease_epoch, "started", None)
            .unwrap();
        assert_eq!(
            s.hosted_cancel_control("cancel-node", &a, &op4, cmd4.lease_epoch)
                .unwrap(),
            None
        );
        assert!(
            s.hosted_cancel_control("other-node", &a, &op4, cmd4.lease_epoch)
                .is_err()
        );
        assert!(
            s.hosted_cancel_control("cancel-node", &a, &op4, cmd4.lease_epoch + 1)
                .is_err()
        );
        let requested = s
            .hosted_cancel(&a, &channel.channel_id, &th4.thread_id, 3)
            .unwrap();
        assert_eq!(requested.state, "cancel_requested");
        assert_eq!(
            s.hosted_cancel_control("cancel-node", &a, &op4, cmd4.lease_epoch)
                .unwrap(),
            Some(requested.revision)
        );
        assert!(
            s.hosted_receipt_with_cancel_revision(
                "cancel-node",
                &a,
                &op4,
                cmd4.lease_epoch,
                "cancelled",
                None,
                Some(requested.revision + 1)
            )
            .is_err()
        );
        s.hosted_receipt_with_cancel_revision(
            "cancel-node",
            &a,
            &op4,
            cmd4.lease_epoch,
            "cancelled",
            None,
            Some(requested.revision),
        )
        .unwrap();
        s.hosted_receipt_with_cancel_revision(
            "cancel-node",
            &a,
            &op4,
            cmd4.lease_epoch,
            "cancelled",
            None,
            Some(requested.revision),
        )
        .unwrap();
        assert_eq!(
            s.hosted_task(&a, &channel.channel_id, &th4.thread_id)
                .unwrap()
                .state,
            "cancelled"
        );
        drop(s);
        let reopened = SqliteChatStore::open_tenant(&db, "tenant-a").unwrap();
        assert_eq!(
            reopened
                .hosted_task(&a, &channel.channel_id, &th.thread_id)
                .unwrap()
                .state,
            "completed"
        );
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn tenant_open_is_explicit_and_bound() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pharos-chat-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let db = dir.join("hosted.sqlite3");
        assert!(SqliteChatStore::open_tenant(&db, "tenant-a").is_err());
        let store = SqliteChatStore::initialize_tenant(&db, "tenant-a").unwrap();
        drop(store);
        assert!(SqliteChatStore::initialize_tenant(&db, "tenant-a").is_err());
        assert!(SqliteChatStore::open_tenant(&db, "tenant-b").is_err());
        let reopened = SqliteChatStore::open_tenant(&db, "tenant-a").unwrap();
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, unix))]
mod human_schema_migration_tests {
    use super::*;
    use crate::{ChatActor, ChatActorKind};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    #[test]
    fn v1_to_v2_preserves_existing_channel_and_reopens() {
        let dir = std::env::temp_dir().join(format!("pharos-migrate-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("collaboration.sqlite3");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let mut conn = Connection::open(&path).unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        conn.pragma_update(None, "application_id", 0x50484348_i64)
            .unwrap();
        conn.pragma_update(None, "user_version", 1_i64).unwrap();
        conn.execute_batch(HOSTED_SCHEMA).unwrap();
        conn.execute("INSERT INTO hosted_tenant_metadata VALUES (?1)", ["tenant"])
            .unwrap();
        drop(conn);
        let store = SqliteChatStore::open_tenant_version(&path, "tenant", 1).unwrap();
        let actor = ChatActor {
            kind: ChatActorKind::User,
            actor_id: "owner".into(),
            owner_principal_id: "owner".into(),
            membership_instance: "membership".into(),
            session_ref: None,
        };
        let channel = store
            .hosted_create_channel(&actor, "Preserved", "existing")
            .unwrap()
            .channel_id;
        drop(store);
        assert!(SqliteChatStore::open_tenant(&path, "tenant").is_err());
        assert!(SqliteChatStore::migrate_tenant_v1_to_v2(&path, "foreign").is_err());
        SqliteChatStore::migrate_tenant_v1_to_v2(&path, "tenant").unwrap();
        let reopened = SqliteChatStore::open_tenant_version(&path, "tenant", 2).unwrap();
        assert_eq!(
            reopened.hosted_channels(&actor).unwrap()[0].channel_id,
            channel
        );
        assert!(SqliteChatStore::migrate_tenant_v1_to_v2(&path, "tenant").is_err());
    }
    #[test]
    fn old_unreleased_v2_is_rejected_without_mutation() {
        let dir = std::env::temp_dir().join(format!("pharos-old-v2-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("db");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let mut conn = Connection::open(&path).unwrap();
        pharos_store_schema::migrate_chat_v3(&mut conn).unwrap();
        conn.pragma_update(None, "application_id", 0x50484348_i64)
            .unwrap();
        conn.pragma_update(None, "user_version", 2_i64).unwrap();
        conn.execute_batch(HOSTED_SCHEMA).unwrap();
        let old_schema = crate::human_requests::SCHEMA.replace(
            "'unsupported','uncertain','not_authorized'",
            "'unsupported','uncertain'",
        );
        conn.execute_batch(&old_schema).unwrap();
        conn.execute("INSERT INTO hosted_tenant_metadata VALUES ('tenant')", [])
            .unwrap();
        drop(conn);
        assert!(SqliteChatStore::open_tenant(&path, "tenant").is_err());
        let conn = Connection::open(&path).unwrap();
        let schema: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name='hosted_cancel_reports'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!schema.contains("not_authorized"));
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);
    }
}

#[cfg(test)]
mod membership_baseline_tests {
    use super::*;
    use crate::{ChatActor, ChatActorKind};
    #[test]
    fn actual_sqlite_owner_add_remove_and_rejoined_member_denial() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            SqliteChatStore::initialize_tenant(&dir.path().join("chat.sqlite"), "fixture-tenant")
                .unwrap();
        let actor = |p: &str, m: &str| ChatActor {
            kind: ChatActorKind::User,
            actor_id: p.into(),
            owner_principal_id: p.into(),
            membership_instance: m.into(),
            session_ref: None,
        };
        let owner = actor("owner", "owner-instance");
        let member = actor("member", "member-instance");
        let rejoined = actor("member", "new-instance");
        let ch = store
            .hosted_create_channel(&owner, "Fixture", "owner-key")
            .unwrap()
            .channel_id;
        assert!(store.hosted_threads(&member, &ch).is_err());
        store
            .hosted_set_member(&owner, &ch, &member, "member", true)
            .unwrap();
        assert!(store.hosted_threads(&member, &ch).is_ok());
        assert!(store.hosted_threads(&rejoined, &ch).is_err());
        assert!(
            store
                .hosted_set_member(&member, &ch, &owner, "member", false)
                .is_err()
        );
        assert!(
            store
                .hosted_set_member(&owner, &ch, &owner, "member", false)
                .is_err()
        );
        store
            .hosted_set_member(&owner, &ch, &member, "member", false)
            .unwrap();
        assert!(store.hosted_threads(&member, &ch).is_err());
    }
}
