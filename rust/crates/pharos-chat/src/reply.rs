//! Stable `replyOnce` entity IDs (parity with Swift DistributedChatRegistry).

use sha2::{Digest, Sha256};

/// Scope used when the S3 trust-group UUID is not yet available.
pub const REPLY_ONCE_SCOPE_LOCAL: &str = "local";

/// Compute `reply-<sha256 hex>` for an idempotent Thread reply.
///
/// Swift encodes `["pharos-chat-reply-v1", groupUUID, roomID, memberID,
/// originalMessageID]` with sorted-keys JSONEncoder. Arrays keep element order;
/// we emit the same JSON array bytes.
pub fn reply_once_id(
    scope_id: &str,
    room_id: &str,
    member_id: &str,
    original_message_id: &str,
) -> String {
    let key = serde_json::json!([
        "pharos-chat-reply-v1",
        scope_id,
        room_id,
        member_id,
        original_message_id,
    ]);
    let bytes = serde_json::to_vec(&key).expect("replyOnce key is valid JSON");
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("reply-{hex}")
}

/// Preserve historical Channel reply identity; child identity also includes its parent.
pub fn chat_reply_once_id(
    namespace: &str,
    scope: &crate::ConversationRef,
    member: &str,
    original: &str,
) -> String {
    if scope.thread_id().is_none() {
        return reply_once_id(namespace, scope.channel_id(), member, original);
    }
    let key = serde_json::json!([
        "pharos-chat-thread-reply-v1",
        namespace,
        scope.channel_id(),
        scope.id(),
        member,
        original
    ]);
    let digest = Sha256::digest(serde_json::to_vec(&key).expect("reply identity"));
    format!("reply-{digest:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_once_id_is_stable() {
        let a = reply_once_id("local", "room-1", "grokbot", "msg-1");
        let b = reply_once_id("local", "room-1", "grokbot", "msg-1");
        assert_eq!(a, b);
        assert!(a.starts_with("reply-"));
        assert_eq!(a.len(), "reply-".len() + 64);
    }

    #[test]
    fn reply_once_id_changes_with_inputs() {
        let a = reply_once_id("local", "room-1", "grokbot", "msg-1");
        let b = reply_once_id("local", "room-1", "grokbot", "msg-2");
        assert_ne!(a, b);
    }
}
