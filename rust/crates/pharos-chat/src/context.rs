//! Read-only, exact-child windows captured at a durable message high-water mark.
use crate::{ChatError, ConversationRef, SqliteChatStore};
use pharos_api::chat::{ThreadContextPage, ThreadContextQuery};
use rusqlite::params;
impl SqliteChatStore {
    pub fn thread_context(
        &self,
        scope: &ConversationRef,
        query: ThreadContextQuery,
    ) -> Result<ThreadContextPage, ChatError> {
        let limit = query.limit.unwrap_or(20);
        if scope.thread_id().is_none()
            || !(1..=200).contains(&limit)
            || query.offset > i64::MAX as u64
        {
            return Err(ChatError::InvalidRequest(
                "context requires an exact child, limit1..200 and a valid offset".into(),
            ));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        Self::validate_conversation(&tx, scope, false)?;
        let ordinal = |id: &str| -> Result<i64, ChatError> {
            Self::chat_message_in_conn(&tx, scope, id)?;
            Ok(
                tx.query_row("SELECT rowid FROM chat_messages WHERE id=?1", [id], |r| {
                    r.get(0)
                })?,
            )
        };
        let high=match query.snapshot.as_deref() {
            Some(id)=>ordinal(id)?,
            None=>tx.query_row("SELECT COALESCE(MAX(rowid),0) FROM chat_messages WHERE channel_id=?1 AND thread_id=?2",params![scope.channel_id(),scope.id()],|r|r.get(0))?,
        };
        let low = query
            .start
            .as_deref()
            .map(ordinal)
            .transpose()?
            .unwrap_or(0);
        if low > high {
            return Err(ChatError::InvalidRequest(
                "start is after the captured snapshot".into(),
            ));
        }
        let snapshot_message_id = if high == 0 {
            None
        } else {
            Some(
                tx.query_row("SELECT id FROM chat_messages WHERE rowid=?1", [high], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        };
        let oldest = query.oldest || query.start.is_some();
        let total:i64=tx.query_row("SELECT COUNT(*) FROM chat_messages WHERE channel_id=?1 AND thread_id=?2 AND rowid>=?3 AND rowid<=?4",params![scope.channel_id(),scope.id(),low,high],|r|r.get(0))?;
        let order = if oldest { "ASC" } else { "DESC" };
        let sql = format!(
            "SELECT id FROM chat_messages WHERE channel_id=?1 AND thread_id=?2 AND rowid>=?3 AND rowid<=?4 ORDER BY rowid {order} LIMIT ?5 OFFSET ?6"
        );
        let mut ids = tx
            .prepare(&sql)?
            .query_map(
                params![
                    scope.channel_id(),
                    scope.id(),
                    low,
                    high,
                    limit,
                    query.offset as i64
                ],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !oldest {
            ids.reverse();
        }
        let messages = ids
            .iter()
            .map(|id| Self::chat_message_in_conn(&tx, scope, id))
            .collect::<Result<Vec<_>, _>>()?;
        let next = query.offset.saturating_add(messages.len() as u64);
        let has_more = next < (total as u64);
        let page = ThreadContextPage {
            conversation: scope.clone(),
            messages,
            snapshot_message_id,
            total: total as u64,
            offset: query.offset,
            oldest,
            has_more,
            next_offset: has_more.then_some(next),
        };
        tx.commit()?;
        Ok(page)
    }
}
