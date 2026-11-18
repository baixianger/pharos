//! Durable ordering for lifecycle hook reports consumed by Thread delivery.
//! It stores a payload hash, never the report body or credentials. Applying a
//! Session update is a separate boundary: an interrupted application stays
//! `pending`, and a duplicate must not be silently applied again.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{ChatError, SqliteChatStore};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookReceipt {
    pub sequence: i64,
    pub event_id: String,
    pub application_state: String,
}

pub struct ChatHookContext<'a> {
    pub conversation: &'a crate::ConversationRef,
    pub member: &'a str,
    pub binding_version: i64,
    pub token: Option<&'a str>,
}

impl SqliteChatStore {
    pub fn latest_session_hook(&self, session: &str) -> Result<Option<HookReceipt>, ChatError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT sequence,event_id,application_state FROM chat_session_hook_events
            WHERE session_id=?1 ORDER BY sequence DESC LIMIT 1",
                [session],
                |r| {
                    Ok(HookReceipt {
                        sequence: r.get(0)?,
                        event_id: r.get(1)?,
                        application_state: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }
    pub fn claim_session_hook(
        &self,
        session: &str,
        event: &str,
        sequence: i64,
        payload: &str,
    ) -> Result<(bool, HookReceipt), ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = Self::claim_session_hook_in_conn(&tx, session, event, sequence, payload)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn claim_chat_session_hook(
        &self,
        scope: &crate::ConversationRef,
        member: &str,
        session: &str,
        event: &str,
        sequence: i64,
        payload: &str,
    ) -> Result<(bool, HookReceipt), ChatError> {
        self.claim_chat_hook_inner(scope, member, None, None, session, event, sequence, payload)
    }
    pub fn claim_chat_hook(
        &self,
        context: ChatHookContext<'_>,
        session: &str,
        event: &str,
        sequence: i64,
        payload: &str,
    ) -> Result<(bool, HookReceipt), ChatError> {
        self.claim_chat_hook_inner(
            context.conversation,
            context.member,
            Some(context.binding_version),
            context.token,
            session,
            event,
            sequence,
            payload,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn claim_chat_hook_inner(
        &self,
        scope: &crate::ConversationRef,
        member: &str,
        version: Option<i64>,
        token: Option<&str>,
        session: &str,
        event: &str,
        sequence: i64,
        payload: &str,
    ) -> Result<(bool, HookReceipt), ChatError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::validate_conversation(&tx, scope, false)?;
        Self::require_scoped_binding(&tx, scope, member)?;
        let binding = Self::binding_in_scope(&tx, scope, member)?
            .ok_or_else(|| ChatError::MemberNotFound(member.into()))?;
        if let Some(token) = token {
            let cap = Self::authenticate_chat_token_in_conn(&tx, scope, token)?
                .ok_or_else(|| ChatError::CapabilityRejected("revoked capability".into()))?;
            if cap.member_id != member {
                return Err(ChatError::CapabilityRejected("wrong member".into()));
            }
        }
        if binding.session_id != session || version.is_some_and(|v| v != binding.version) {
            return Err(ChatError::Conflict(
                "hook Session differs from current scoped binding".into(),
            ));
        }
        let attributed=serde_json::json!({"conversation":scope,"memberId":member,"sessionId":session,"bindingVersion":binding.version,"payload":payload}).to_string();
        let result = Self::claim_session_hook_in_conn(&tx, session, event, sequence, &attributed)?;
        if result.0 {
            tx.execute("UPDATE chat_session_hook_events SET conversation_kind=?1,channel_id=?2,thread_id=?3,conversation_id=?4,member_id=?5,binding_version=?6 WHERE session_id=?7 AND event_id=?8",params![scope.kind(),scope.channel_id(),scope.thread_id(),scope.id(),member,binding.version,session,event])?;
        }
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn claim_session_hook_in_conn(
        tx: &rusqlite::Connection,
        session: &str,
        event_id: &str,
        sequence: i64,
        payload: &str,
    ) -> Result<(bool, HookReceipt), ChatError> {
        if sequence < 0 || event_id.trim().is_empty() || event_id.len() > 120 {
            return Err(ChatError::InvalidRequest(
                "hook sequence must be nonnegative and eventId 1..=120 bytes".into(),
            ));
        }
        let hash = format!("{:x}", Sha256::digest(payload.as_bytes()));
        let existing: Option<(i64, String, String, String)> = tx.query_row(
            "SELECT sequence, event_id, payload_hash, application_state FROM chat_session_hook_events WHERE session_id=?1 AND event_id=?2",
            [session,event_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
        if let Some((last, id, previous_hash, state)) = existing {
            if last == sequence && id == event_id && previous_hash == hash {
                return Ok((
                    false,
                    HookReceipt {
                        sequence,
                        event_id: id,
                        application_state: state,
                    },
                ));
            }
            if sequence <= last || id == event_id {
                return Err(ChatError::Conflict(
                    "stale hook sequence or reused eventId".into(),
                ));
            }
        }
        let last: Option<i64> = tx.query_row(
            "SELECT MAX(sequence) FROM chat_session_hook_events WHERE session_id=?1",
            [session],
            |r| r.get(0),
        )?;
        if last.is_some_and(|last| sequence <= last) {
            return Err(ChatError::Conflict("stale hook sequence".into()));
        }
        tx.execute("INSERT INTO chat_session_hook_events(session_id, sequence, event_id, payload_hash, application_state)
            VALUES (?1, ?2, ?3, ?4, 'pending')",
            params![session, sequence, event_id, hash])?;
        Ok((
            true,
            HookReceipt {
                sequence,
                event_id: event_id.into(),
                application_state: "pending".into(),
            },
        ))
    }

    pub fn has_ordered_session_hooks(&self, session: &str) -> Result<bool, ChatError> {
        Ok(self.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_session_hook_events WHERE session_id=?1)",
            [session],
            |r| r.get(0),
        )?)
    }

    pub fn complete_session_hook(
        &self,
        session: &str,
        sequence: i64,
        success: bool,
    ) -> Result<(), ChatError> {
        self.lock()?.execute("UPDATE chat_session_hook_events SET application_state=?1 WHERE session_id=?2 AND sequence=?3 AND application_state='pending'",
            params![if success { "applied" } else { "failed" }, session, sequence])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hook_receipts_survive_reopen_and_reject_stale_conflicting_reports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replica.sqlite3");
        let store = SqliteChatStore::open(&path).unwrap();
        assert!(store.claim_session_hook("s1", "e2", 2, "idle").unwrap().0);
        // A crash before apply is visible as pending, not an applied success.
        drop(store);
        let store = SqliteChatStore::open(&path).unwrap();
        let (accepted, pending) = store.claim_session_hook("s1", "e2", 2, "idle").unwrap();
        assert!(!accepted);
        assert_eq!(pending.application_state, "pending");
        assert!(store.claim_session_hook("s1", "e1", 1, "working").is_err());
        assert!(store.claim_session_hook("s1", "e2", 2, "stopped").is_err());
        store.complete_session_hook("s1", 2, true).unwrap();
        assert_eq!(
            store
                .claim_session_hook("s1", "e2", 2, "idle")
                .unwrap()
                .1
                .application_state,
            "applied"
        );
        assert!(
            store
                .claim_session_hook("s2", "e1", 1, "working")
                .unwrap()
                .0
        );
    }
}
