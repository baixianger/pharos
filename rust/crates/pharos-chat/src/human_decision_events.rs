//! Bounded trusted reads of canonical human decision outbox events.
use crate::{ChatActor, ChatError, SqliteChatStore};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanDecisionEvent {
    pub sequence: i64,
    pub request_id: String,
    pub source_hash: String,
    pub source_revision: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanDecisionCursor {
    pub tenant_id: String,
    pub channel_id: String,
    pub thread_id: String,
    pub source_kind: String,
    pub sequence: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanDecisionPage {
    pub events: Vec<HumanDecisionEvent>,
    pub next_cursor: Option<HumanDecisionCursor>,
    pub has_more: bool,
}
fn invalid() -> ChatError {
    ChatError::InvalidRequest("human decision event cursor or scope".into())
}
fn missing() -> ChatError {
    ChatError::NotFound("human decision event scope".into())
}

impl SqliteChatStore {
    /// Trusted source-filtered event references; the caller must independently
    /// revalidate tenant identity and source authority before using a decision.
    pub fn human_decision_events(
        &self,
        actor: &ChatActor,
        channel: &str,
        thread: &str,
        source_kind: &str,
        cursor: Option<&HumanDecisionCursor>,
        limit: u32,
    ) -> Result<HumanDecisionPage, ChatError> {
        let mut c = self.lock()?;
        let tx = c.transaction()?;
        let authorized: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM hosted_roles r JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key JOIN channels c ON c.id=r.channel_id JOIN chat_threads t ON t.channel_id=c.id WHERE r.channel_id=?1 AND r.member_key=?2 AND m.deleted=0 AND c.deleted=0 AND t.id=?3)", params![channel,actor.member_key(),thread], |r| r.get(0))?;
        if !authorized {
            return Err(missing());
        }
        let page = read_page(&tx, channel, thread, source_kind, cursor, limit)?;
        tx.commit()?;
        Ok(page)
    }
}
fn read_page(
    c: &Connection,
    channel: &str,
    thread: &str,
    source_kind: &str,
    cursor: Option<&HumanDecisionCursor>,
    limit: u32,
) -> Result<HumanDecisionPage, ChatError> {
    if !(1..=100).contains(&limit)
        || !matches!(
            source_kind,
            "product_feedback_reopen" | "product_feedback_evidence"
        )
    {
        return Err(invalid());
    }
    let tenant: String = c.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
        r.get(0)
    })?;
    let mut after = 0;
    if let Some(cur) = cursor {
        if cur.tenant_id != tenant
            || cur.channel_id != channel
            || cur.thread_id != thread
            || cur.source_kind != source_kind
            || cur.sequence <= 0
        {
            return Err(invalid());
        }
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM hosted_outbox WHERE sequence=?1)",
            [cur.sequence],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(ChatError::InvalidRequest(
                "human decision cursor expired".into(),
            ));
        }
        after = cur.sequence;
    }
    // At most limit+1 primary-key ordered rows are fetched, including foreign
    // scopes; the extra row determines whether this bounded window has more.
    let mut q = c.prepare("SELECT sequence,channel_id,event_kind,entity_id FROM hosted_outbox WHERE sequence>?1 ORDER BY sequence LIMIT ?2")?;
    let rows = q
        .query_map(params![after, limit + 1], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let has_more = rows.len() > limit as usize;
    let mut events = Vec::new();
    let mut watermark = after;
    for (seq, ch, kind, id) in rows.into_iter().take(limit as usize) {
        watermark = seq;
        if ch != channel || kind != "human_request_decided" {
            continue;
        }
        let row: Option<(String,String,String,String,String)> = c.query_row("SELECT h.id,h.source_hash,h.source_revision,h.thread_id,h.source_kind FROM human_decisions d JOIN human_requests h ON h.id=d.request_id AND h.channel_id=?2 WHERE d.id=?1",params![id,channel],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        let (request_id, source_hash, source_revision, row_thread, row_kind) =
            row.ok_or_else(|| ChatError::Store("invalid human decision outbox relation".into()))?;
        if row_thread == thread && row_kind == source_kind {
            events.push(HumanDecisionEvent {
                sequence: seq,
                request_id,
                source_hash,
                source_revision,
            });
        }
    }
    let next_cursor = if watermark > 0 {
        Some(HumanDecisionCursor {
            tenant_id: tenant,
            channel_id: channel.into(),
            thread_id: thread.into(),
            source_kind: source_kind.into(),
            sequence: watermark,
        })
    } else {
        None
    };
    Ok(HumanDecisionPage {
        events,
        next_cursor,
        has_more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ChatActorKind,
        human_requests::{Answer, OptionItem, Source, Spec},
    };
    fn actor(id: &str) -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: "membership".into(),
            session_ref: None,
        }
    }
    #[test]
    fn bounded_windows_resume_sparse_events_and_recheck_membership() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteChatStore::initialize_tenant(&dir.path().join("db"), "test").unwrap();
        let owner = actor("owner");
        let member = actor("member");
        let channel = store
            .hosted_create_channel(&owner, "channel", "key")
            .unwrap()
            .channel_id;
        let thread = store
            .hosted_create_thread(&owner, &channel, "thread", "thread-key")
            .unwrap()
            .thread_id;
        store
            .hosted_set_member(&owner, &channel, &member, "member", true)
            .unwrap();
        let spec = Spec {
            kind: "choice".into(),
            question: "Choose".into(),
            options: vec![OptionItem {
                id: "yes".into(),
                label: "Yes".into(),
            }],
            eligible: "reviewers".into(),
            expires_at: None,
        };
        let mut expected = Vec::new();
        for n in 0..2 {
            {
                let c = store.lock().unwrap();
                for i in 0..125 {
                    c.execute("INSERT INTO hosted_outbox(channel_id,event_kind,entity_id,created_at) VALUES('foreign','noise',?1,1)",[format!("{n}-{i}")]).unwrap();
                }
            }
            let source = Source {
                kind: "product_feedback_reopen".into(),
                id: format!("source-{n}"),
                revision: "1".into(),
                hash: format!("hash-{n}"),
            };
            let request = store
                .human_request_create(
                    &owner,
                    &channel,
                    &thread,
                    &format!("create-{n}"),
                    &spec,
                    &source,
                )
                .unwrap();
            store
                .human_decide(
                    &owner,
                    &channel,
                    &request.id,
                    1,
                    &format!("answer-{n}"),
                    &Answer {
                        option_id: Some("yes".into()),
                        text: None,
                    },
                )
                .unwrap();
            expected.push(request.id);
        }
        let mut cursor = None;
        let mut seen = Vec::new();
        let mut empty_windows = 0;
        loop {
            let page = store
                .human_decision_events(
                    &member,
                    &channel,
                    &thread,
                    "product_feedback_reopen",
                    cursor.as_ref(),
                    10,
                )
                .unwrap();
            if page.events.is_empty() && page.has_more {
                empty_windows += 1;
            }
            seen.extend(page.events.iter().map(|e| e.request_id.clone()));
            cursor = page.next_cursor;
            if !page.has_more {
                break;
            }
        }
        assert!(empty_windows > 10);
        assert_eq!(seen, expected);
        let idle = store
            .human_decision_events(
                &member,
                &channel,
                &thread,
                "product_feedback_reopen",
                cursor.as_ref(),
                10,
            )
            .unwrap();
        assert!(!idle.has_more && idle.events.is_empty());
        assert_eq!(idle.next_cursor, cursor);
        let mut wrong = cursor.unwrap();
        wrong.channel_id = "other".into();
        assert!(
            store
                .human_decision_events(
                    &member,
                    &channel,
                    &thread,
                    "product_feedback_reopen",
                    Some(&wrong),
                    10
                )
                .is_err()
        );
        store
            .hosted_set_member(&owner, &channel, &member, "member", false)
            .unwrap();
        assert!(
            store
                .human_decision_events(
                    &member,
                    &channel,
                    &thread,
                    "product_feedback_reopen",
                    None,
                    10
                )
                .is_err()
        );
    }
}
