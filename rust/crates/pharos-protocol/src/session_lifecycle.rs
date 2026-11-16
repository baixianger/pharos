//! Session lifecycle wire contract: archive / restore / delete (REPORT §17.10, P13).
//!
//! Additive to `CONTRACTS_VERSION = "0.1.0"`: bodies carry their own
//! `payloadVersion` so future changes negotiate cleanly without re-tagging Phase 0.

use serde::{Deserialize, Serialize};

use crate::AdapterKind;

/// Payload schema version for session lifecycle requests and responses.
pub const LIFECYCLE_VERSION: u32 = 1;
/// Maximum byte length of a lifecycle idempotency key.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 512;

/// Canonical wire strings for lifecycle action kinds.
pub mod action_kind {
    pub const ARCHIVE: &str = "archive";
    pub const RESTORE: &str = "restore";
    pub const DELETE: &str = "delete";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionLifecycleAction {
    Archive,
    Restore,
    Delete,
}

impl SessionLifecycleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Archive => action_kind::ARCHIVE,
            Self::Restore => action_kind::RESTORE,
            Self::Delete => action_kind::DELETE,
        }
    }
}

/// Work still active in a session, returned on `409 sessionActive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActivityItem {
    /// Activity category (`"turn"`, `"subagent"`, `"job"`, `"schedule"`, etc.).
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLifecycleRequest {
    pub payload_version: u32,
    pub session_id: String,
    pub action: SessionLifecycleAction,
    /// Caller-generated; replaying the same key + body is idempotent.
    pub idempotency_key: String,
    /// Archive / delete: stop active work instead of failing with `sessionActive`.
    #[serde(default)]
    pub stop_activity: bool,
    /// Delete only: explicit echo of `session_id` typed/confirmed by the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_session_id: Option<String>,
}

impl SessionLifecycleRequest {
    pub fn validate(&self) -> Result<(), SessionLifecycleErrorCode> {
        if self.payload_version != LIFECYCLE_VERSION {
            return Err(SessionLifecycleErrorCode::InvalidRequest);
        }
        if self.session_id.trim().is_empty() || self.session_id.len() > 512 {
            return Err(SessionLifecycleErrorCode::InvalidRequest);
        }
        if self.idempotency_key.trim().is_empty()
            || self.idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        {
            return Err(SessionLifecycleErrorCode::InvalidRequest);
        }
        if self.action == SessionLifecycleAction::Delete
            && self.confirm_session_id.as_deref() != Some(self.session_id.as_str())
        {
            return Err(SessionLifecycleErrorCode::InvalidRequest);
        }
        if self.stop_activity && self.action == SessionLifecycleAction::Restore {
            return Err(SessionLifecycleErrorCode::InvalidRequest);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLifecycleResponse {
    pub payload_version: u32,
    pub session_id: String,
    pub action: SessionLifecycleAction,
    /// `false` when already in the requested state (idempotent no-op).
    pub applied: bool,
    pub archived: bool,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_session_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Vec<SessionActivityItem>>,
}

/// Per-verb lifecycle capability advertised honestly by an adapter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleVerbCapability {
    pub supported: bool,
    #[serde(default)]
    pub requires_confirmation: bool,
    #[serde(default)]
    pub stops_running_work: bool,
    #[serde(default)]
    pub permanent: bool,
}

/// Complete session lifecycle capability matrix surfaced to clients.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLifecycleCapabilities {
    pub archive: LifecycleVerbCapability,
    pub restore: LifecycleVerbCapability,
    pub delete: LifecycleVerbCapability,
    #[serde(default)]
    pub list_archived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionLifecycleErrorCode {
    Unauthorized,
    UnknownSession,
    SessionActive,
    UnsupportedOperation,
    InvalidRequest,
    ProviderRefused,
    StorageFailed,
    Internal,
}

/// Canonical provider lifecycle capability truth table (`drafts/session-archive-delete.md` §2).
pub fn lifecycle_capabilities_for(kind: AdapterKind) -> SessionLifecycleCapabilities {
    match kind {
        AdapterKind::Codex => SessionLifecycleCapabilities {
            archive: LifecycleVerbCapability {
                supported: true,
                requires_confirmation: false,
                stops_running_work: true,
                permanent: false,
            },
            restore: LifecycleVerbCapability {
                supported: true,
                requires_confirmation: false,
                stops_running_work: false,
                permanent: false,
            },
            delete: LifecycleVerbCapability {
                supported: true,
                requires_confirmation: true,
                stops_running_work: true,
                permanent: true,
            },
            list_archived: true,
        },
        AdapterKind::Dsh => SessionLifecycleCapabilities {
            archive: LifecycleVerbCapability {
                supported: true,
                requires_confirmation: false,
                stops_running_work: true,
                permanent: false,
            },
            restore: LifecycleVerbCapability {
                supported: true,
                requires_confirmation: false,
                stops_running_work: false,
                permanent: false,
            },
            // dsh omits session delete by design.
            delete: LifecycleVerbCapability::default(),
            list_archived: true,
        },
        AdapterKind::Cursor
        | AdapterKind::CursorAcp
        | AdapterKind::Acp
        | AdapterKind::Claude
        | AdapterKind::Agy
        | AdapterKind::Grokbot
        | AdapterKind::OpenCode => SessionLifecycleCapabilities::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_requires_confirm_echo() {
        let mut req = SessionLifecycleRequest {
            payload_version: LIFECYCLE_VERSION,
            session_id: "sess-1".into(),
            action: SessionLifecycleAction::Delete,
            idempotency_key: "key-1".into(),
            stop_activity: false,
            confirm_session_id: None,
        };
        assert_eq!(
            req.validate(),
            Err(SessionLifecycleErrorCode::InvalidRequest)
        );
        req.confirm_session_id = Some("wrong".into());
        assert_eq!(
            req.validate(),
            Err(SessionLifecycleErrorCode::InvalidRequest)
        );
        req.confirm_session_id = Some("sess-1".into());
        assert_eq!(req.validate(), Ok(()));
    }

    #[test]
    fn capability_table_matches_provider_truth() {
        let codex = lifecycle_capabilities_for(AdapterKind::Codex);
        assert!(codex.archive.supported && codex.restore.supported && codex.delete.supported);
        assert!(codex.delete.permanent && codex.delete.requires_confirmation);
        assert!(codex.list_archived);

        let dsh = lifecycle_capabilities_for(AdapterKind::Dsh);
        assert!(dsh.archive.supported && dsh.restore.supported && dsh.list_archived);
        assert!(!dsh.delete.supported);

        let claude = lifecycle_capabilities_for(AdapterKind::Claude);
        assert!(!claude.archive.supported && !claude.delete.supported && !claude.list_archived);
    }
}
