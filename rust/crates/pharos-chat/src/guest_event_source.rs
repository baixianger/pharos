//! Trusted source lookup for guest events. This is not effect authorization.
use crate::{ChatError, SqliteChatStore};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuestEventSubject {
    Agent {
        home_tenant_id: String,
        agent_id: String,
        owner_principal_id: String,
        owner_membership_id: String,
    },
    Human {
        home_tenant_id: String,
        principal_id: String,
        membership_id: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuestEventEntity {
    Thread {
        thread_id: String,
    },
    ThreadMessage {
        thread_id: String,
        message_id: String,
    },
    ChannelMessage {
        message_id: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestEventSource {
    pub sequence: i64,
    pub channel_id: String,
    pub grant_id: String,
    pub grant_epoch: i64,
    pub subject: GuestEventSubject,
    pub entity: GuestEventEntity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuestEventSourceResult {
    Found(GuestEventSource),
    InvalidSource,
    Unavailable,
}
fn missing() -> ChatError {
    ChatError::NotFound("guest event source".into())
}

impl SqliteChatStore {
    /// Trusted internal lookup. Callers must independently revalidate home identity and
    /// current grant before every effect; this lookup is not an authorization receipt.
    pub fn guest_event_source(&self, sequence: i64, channel: &str) -> GuestEventSourceResult {
        let result = self.lock().and_then(|mut c| {
            let tx = c.transaction()?;
            let source = lookup(&tx, sequence, channel)?;
            tx.commit()?;
            Ok(source)
        });
        match result {
            Ok(source) => GuestEventSourceResult::Found(source),
            Err(ChatError::NotFound(_)) => GuestEventSourceResult::InvalidSource,
            Err(_) => GuestEventSourceResult::Unavailable,
        }
    }
}
fn lookup(c: &Connection, sequence: i64, channel: &str) -> Result<GuestEventSource, ChatError> {
    let (subject_kind, grant_id, epoch, kind, entity): (String, String, i64, String, String) = c.query_row(
        "SELECT subject_kind,grant_id,grant_epoch,kind,entity_id FROM guest_event_origins WHERE event_sequence=?1 AND channel_id=?2",
        params![sequence, channel], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?.ok_or_else(missing)?;
    // The outbox can have been collected. If it remains, it must agree exactly.
    let outbox: Option<(String, String, String)> = c
        .query_row(
            "SELECT channel_id,event_kind,entity_id FROM hosted_outbox WHERE sequence=?1",
            [sequence],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((ch, k, id)) = outbox {
        if ch != channel || k != kind || id != entity {
            return Err(missing());
        }
    }
    let subject = match subject_kind.as_str() {
        "agent" => c.query_row("SELECT home_tenant_id,agent_id,owner_principal_id,owner_membership_id FROM guest_channel_grants WHERE id=?1 AND channel_id=?2", params![grant_id,channel], |r| Ok(GuestEventSubject::Agent { home_tenant_id:r.get(0)?, agent_id:r.get(1)?, owner_principal_id:r.get(2)?, owner_membership_id:r.get(3)? })).optional()?.ok_or_else(missing)?,
        "human" => c.query_row("SELECT home_tenant_id,principal_id,membership_id FROM guest_human_grants WHERE id=?1 AND channel_id=?2", params![grant_id,channel], |r| Ok(GuestEventSubject::Human { home_tenant_id:r.get(0)?, principal_id:r.get(1)?, membership_id:r.get(2)? })).optional()?.ok_or_else(missing)?,
        _ => return Err(missing()),
    };
    let object = match kind.as_str() {
        "guest_thread_created" => {
            let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM chat_threads t JOIN guest_operations op ON op.result_id=t.id AND op.kind='thread' AND op.grant_id=?1 WHERE t.id=?2 AND t.channel_id=?3)", params![grant_id,entity,channel], |r| r.get(0))?;
            if !exists {
                return Err(missing());
            }
            GuestEventEntity::Thread { thread_id: entity }
        }
        "guest_message_posted" | "guest_channel_message_posted" => {
            // Compare the canonical database columns to the complete stored entity;
            // never trust a split of an untrusted thread:message string.
            let sql = match subject_kind.as_str() {
                "agent" => {
                    "SELECT m.id,m.thread_id FROM chat_messages m JOIN guest_message_authors a ON a.message_id=m.id JOIN guest_channel_grants g ON g.id=a.grant_id WHERE m.channel_id=?1 AND a.grant_id=?2 AND a.grant_epoch=?3 AND a.home_tenant_id=g.home_tenant_id AND a.agent_id=g.agent_id AND a.owner_principal_id=g.owner_principal_id AND a.owner_membership_id=g.owner_membership_id AND ((?4='guest_channel_message_posted' AND m.thread_id IS NULL AND m.id=?5) OR (?4='guest_message_posted' AND m.thread_id IS NOT NULL AND m.thread_id || ':' || m.id=?5 AND EXISTS(SELECT 1 FROM chat_threads t WHERE t.id=m.thread_id AND t.channel_id=m.channel_id)))"
                }
                _ => {
                    "SELECT m.id,m.thread_id FROM chat_messages m JOIN guest_human_message_authors a ON a.message_id=m.id JOIN guest_human_grants g ON g.id=a.grant_id WHERE m.channel_id=?1 AND a.grant_id=?2 AND a.grant_epoch=?3 AND a.home_tenant_id=g.home_tenant_id AND a.principal_id=g.principal_id AND a.membership_id=g.membership_id AND ((?4='guest_channel_message_posted' AND m.thread_id IS NULL AND m.id=?5) OR (?4='guest_message_posted' AND m.thread_id IS NOT NULL AND m.thread_id || ':' || m.id=?5 AND EXISTS(SELECT 1 FROM chat_threads t WHERE t.id=m.thread_id AND t.channel_id=m.channel_id)))"
                }
            };
            let (message_id, thread_id): (String, Option<String>) = c
                .query_row(sql, params![channel, grant_id, epoch, kind, entity], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?
                .ok_or_else(missing)?;
            match thread_id {
                Some(thread_id) => GuestEventEntity::ThreadMessage {
                    thread_id,
                    message_id,
                },
                None => GuestEventEntity::ChannelMessage { message_id },
            }
        }
        _ => return Err(missing()),
    };
    Ok(GuestEventSource {
        sequence,
        channel_id: channel.into(),
        grant_id,
        grant_epoch: epoch,
        subject,
        entity: object,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_origin_survives_outbox_cleanup_and_rejects_wrong_scope_or_revocation() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE guest_event_origins(event_sequence INTEGER, channel_id TEXT, subject_kind TEXT, grant_id TEXT, grant_epoch INTEGER, kind TEXT, entity_id TEXT);
        CREATE TABLE hosted_outbox(sequence INTEGER,channel_id TEXT,event_kind TEXT,entity_id TEXT);
        CREATE TABLE guest_channel_grants(id TEXT,channel_id TEXT,issuer_member_key TEXT,epoch INTEGER,status TEXT,can_post INTEGER,expires_at INTEGER,home_tenant_id TEXT,agent_id TEXT,owner_principal_id TEXT,owner_membership_id TEXT);
        CREATE TABLE hosted_channel_owners(channel_id TEXT,member_id TEXT);
        CREATE TABLE channel_memberships(channel_id TEXT,member_id TEXT,deleted INTEGER);
        CREATE TABLE channels(id TEXT,deleted INTEGER);
        CREATE TABLE chat_threads(id TEXT,channel_id TEXT);
        CREATE TABLE chat_messages(id TEXT,channel_id TEXT,thread_id TEXT);
        CREATE TABLE guest_message_authors(message_id TEXT,grant_id TEXT,grant_epoch INTEGER,home_tenant_id TEXT,agent_id TEXT,owner_principal_id TEXT,owner_membership_id TEXT);
        INSERT INTO channels VALUES('c',0); INSERT INTO hosted_channel_owners VALUES('c','owner'); INSERT INTO channel_memberships VALUES('c','owner',0);
        INSERT INTO guest_channel_grants VALUES('g','c','owner',7,'active',1,4102444800,'home','agent','principal','membership');
        INSERT INTO chat_threads VALUES('thread','c'); INSERT INTO chat_messages VALUES('msg','c','thread');
        INSERT INTO guest_message_authors VALUES('msg','g',7,'home','agent','principal','membership');
        INSERT INTO guest_event_origins VALUES(1,'c','agent','g',7,'guest_message_posted','thread:msg');
        INSERT INTO hosted_outbox VALUES(1,'c','guest_message_posted','thread:msg');").unwrap();
        let source = lookup(&c, 1, "c").unwrap();
        assert_eq!(
            source.entity,
            GuestEventEntity::ThreadMessage {
                thread_id: "thread".into(),
                message_id: "msg".into()
            }
        );
        assert!(lookup(&c, 1, "other").is_err());
        c.execute("UPDATE hosted_outbox SET entity_id='bad'", [])
            .unwrap();
        assert!(lookup(&c, 1, "c").is_err());
        c.execute("DELETE FROM hosted_outbox", []).unwrap();
        assert_eq!(lookup(&c, 1, "c").unwrap(), source);
        c.execute("UPDATE guest_event_origins SET entity_id='other:msg'", [])
            .unwrap();
        assert!(lookup(&c, 1, "c").is_err());
        c.execute("UPDATE guest_event_origins SET entity_id='thread:msg'", [])
            .unwrap();
        c.execute(
            "UPDATE guest_channel_grants SET status='revoked', epoch=epoch+1",
            [],
        )
        .unwrap();
        assert_eq!(lookup(&c, 1, "c").unwrap(), source);
    }
}
