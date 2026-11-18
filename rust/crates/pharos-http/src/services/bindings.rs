//! Read-only import of the historical group binding JSON file.
//!
//! Active authority lives exclusively in SqliteChatStore's typed conversation
//! bindings. Import is atomic and once-only; the original file is retained.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::persist::{StoreError, read_versioned_store};

pub const LEGACY_BINDINGS_FILE: &str = "thread-bindings.json";
const LEGACY_BINDINGS_STORE_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyBinding {
    thread_id: String,
    member: String,
    session_id: String,
    #[serde(default)]
    agent_type: Option<String>,
    // Historical metadata only; the authoritative binding epoch is in SQLite.
    #[serde(rename = "boundAt")]
    _bound_at: String,
}

/// Historical member-settings decoding only. Settings stores clear these
/// values; the HTTP response composes current typed bindings from SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyBindingView {
    pub thread_id: String,
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
struct LegacyBindingsFile {
    version: u32,
    bindings: Vec<LegacyBinding>,
}

/// Validate the complete legacy file before importing any row. Never rewrite
/// the source, create an independent store or expose a legacy mutation API.
pub fn import_legacy_bindings(
    store: &pharos_chat::SqliteChatStore,
    path: &Path,
) -> Result<(), StoreError> {
    if store
        .legacy_bindings_imported()
        .map_err(binding_store_error)?
    {
        return Ok(());
    }
    let file =
        read_versioned_store::<LegacyBindingsFile>(path, LEGACY_BINDINGS_STORE_VERSION, |file| {
            file.version
        })?;
    let mut rows = BTreeMap::new();
    for binding in file.into_iter().flat_map(|file| file.bindings) {
        if binding.thread_id.trim().is_empty()
            || binding.member.trim().is_empty()
            || binding.session_id.trim().is_empty()
        {
            return Err(StoreError::invalid(
                "legacy binding identifiers must not be empty",
            ));
        }
        let key = (binding.thread_id.clone(), binding.member.clone());
        if rows.insert(key, binding).is_some() {
            return Err(StoreError::corrupt(
                path,
                "duplicate legacy binding identity",
            ));
        }
    }
    let bindings = rows
        .into_values()
        .map(|binding| {
            let (host, _) = super::thread_delivery::split_session_host(&binding.session_id);
            pharos_chat::LegacyChannelBinding {
                legacy_channel: binding.thread_id,
                member_id: binding.member,
                host_id: host.into(),
                provider: binding.agent_type.unwrap_or_default(),
                session_id: binding.session_id,
            }
        })
        .collect::<Vec<_>>();
    store
        .import_legacy_bindings(&bindings)
        .map_err(binding_store_error)
}

fn binding_store_error(error: pharos_chat::ChatError) -> StoreError {
    match error {
        pharos_chat::ChatError::InvalidRequest(message) => StoreError::invalid(message),
        other => StoreError::Corrupt {
            detail: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_chat::{ChatService, ConversationRef, SqliteChatStore};
    use serde_json::json;

    #[test]
    fn missing_legacy_file_does_not_materialize_a_second_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEGACY_BINDINGS_FILE);
        let store = SqliteChatStore::open_in_memory().unwrap();
        import_legacy_bindings(&store, &path).unwrap();
        assert!(!path.exists());
        assert!(store.legacy_bindings_imported().unwrap());
    }

    #[test]
    fn corrupt_version_duplicate_or_empty_identity_is_a_preserved_hard_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEGACY_BINDINGS_FILE);
        for raw in [
            "{ invalid",
            r#"{"version":9,"bindings":[]}"#,
            r#"{"version":1,"bindings":[{"threadId":"c","member":"agent","sessionId":"s1","boundAt":"before"},{"threadId":"c","member":"agent","sessionId":"s2","boundAt":"before"}]}"#,
            r#"{"version":1,"bindings":[{"threadId":"c","member":"","sessionId":"s1","boundAt":"before"}]}"#,
        ] {
            let store = SqliteChatStore::open_in_memory().unwrap();
            std::fs::write(&path, raw).unwrap();
            assert!(import_legacy_bindings(&store, &path).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), raw.as_bytes());
            assert!(!store.legacy_bindings_imported().unwrap());
        }
    }

    #[test]
    fn imported_binding_survives_restart_and_source_cannot_resurrect_a_leave() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("replica.sqlite3");
        let path = dir.path().join(LEGACY_BINDINGS_FILE);
        let store = SqliteChatStore::open(&db).unwrap();
        let c = store
            .create_channel("retained", &[], &["agent".into()], "c")
            .unwrap();
        let scope = ConversationRef::channel(c.channel_id);
        let raw = json!({"version":1,"bindings":[{"threadId":scope.channel_id(),"member":"agent","sessionId":"original-session","agentType":"simulated","boundAt":"before"}]}).to_string();
        std::fs::write(&path, &raw).unwrap();
        import_legacy_bindings(&store, &path).unwrap();
        let original = store.chat_binding(&scope, "agent").unwrap().unwrap();
        drop(store);
        let store = SqliteChatStore::open(&db).unwrap();
        import_legacy_bindings(&store, &path).unwrap();
        assert_eq!(store.chat_binding(&scope, "agent").unwrap(), Some(original));
        assert!(store.leave_chat_member(&scope, "agent").unwrap());
        import_legacy_bindings(&store, &path).unwrap();
        assert!(store.chat_binding(&scope, "agent").unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    }

    #[test]
    fn unresolved_identity_rolls_back_the_whole_import_and_keeps_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEGACY_BINDINGS_FILE);
        let store = SqliteChatStore::open_in_memory().unwrap();
        let c = store
            .create_channel("retained", &[], &["agent".into()], "c")
            .unwrap();
        let scope = ConversationRef::channel(c.channel_id);
        let raw = json!({"version":1,"bindings":[
            {"threadId":scope.channel_id(),"member":"agent","sessionId":"s1","boundAt":"before"},
            {"threadId":"unmapped","member":"agent","sessionId":"s2","boundAt":"before"}
        ]})
        .to_string();
        std::fs::write(&path, &raw).unwrap();
        assert!(import_legacy_bindings(&store, &path).is_err());
        assert!(store.chat_binding(&scope, "agent").unwrap().is_none());
        assert!(!store.legacy_bindings_imported().unwrap());
        assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
    }
}
