use crate::{AdapterKind, NewSessionTarget, PharosApiError};
use serde::{Deserialize, Serialize};

/// `POST /api/v1/sessions` body — start a live vendor session.
///
/// Only usable when the server was started with a live session adapter
/// (`--session-adapter codex`); otherwise the service returns an explicit
/// unavailable error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSessionRequest {
    #[serde(default, alias = "projectPath")]
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, alias = "agentType", skip_serializing_if = "Option::is_none")]
    pub provider: Option<AdapterKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NewSessionTarget>,
}

impl CreateSessionRequest {
    /// Resolve the effective workspace path from either legacy `workspacePath`
    /// or `NewSessionTarget` (P9).
    pub fn resolved_workspace_path(&self) -> Result<String, PharosApiError> {
        let workspace = self.workspace_path.trim();
        let target = match &self.target {
            Some(NewSessionTarget::Directory { path }) | Some(NewSessionTarget::Worktree { path, .. }) => {
                let path = path.trim();
                if path.is_empty() {
                    return Err(PharosApiError::InvalidRequest { message: "target path must not be empty".into() });
                }
                Some(path)
            }
            None => None,
        };
        match (workspace.is_empty(), target) {
            (false, Some(path)) if workspace != path => Err(PharosApiError::InvalidRequest { message: "workspacePath must match target path".into() }),
            (_, Some(path)) => Ok(path.to_owned()),
            (false, None) => Ok(workspace.to_owned()),
            _ => Err(PharosApiError::InvalidRequest { message: "workspacePath or target directory must be provided".into() }),
        }
    }

    /// Resolve effective mode (`mode` overrides, else `permissionPreset`).
    pub fn resolved_mode(&self) -> Option<String> {
        self.mode.clone().or_else(|| self.permission_preset.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_requires_explicit_target_and_resolves_it() {
        let missing = serde_json::json!({"target":{"kind":"worktree","repo":"/repo"}});
        assert!(serde_json::from_value::<CreateSessionRequest>(missing).is_err());
        let valid = serde_json::json!({"target":{"kind":"worktree","repo":"/repo","path":"/worktree"}});
        let parsed: CreateSessionRequest = serde_json::from_value(valid).unwrap();
        assert_eq!(parsed.resolved_workspace_path().unwrap(), "/worktree");
        let mut request = CreateSessionRequest { target: Some(NewSessionTarget::Worktree {
            repo: "/repo".into(), path: "/worktree".into(), base_branch: None, branch_name: None,
        }), ..Default::default() };
        assert_eq!(request.resolved_workspace_path().unwrap(), "/worktree");
        request.workspace_path = "/another".into();
        assert!(request.resolved_workspace_path().is_err());
        request.workspace_path.clear();
        if let Some(NewSessionTarget::Worktree { path, .. }) = &mut request.target { path.clear(); }
        assert!(request.resolved_workspace_path().is_err());
    }
    #[test]
    fn aliases_are_canonical_and_unknown_or_duplicate_fields_are_rejected() {
        let v = serde_json::json!({"projectPath":"/repo", "agentType":"codex"});
        let request: CreateSessionRequest = serde_json::from_value(v).unwrap();
        let canonical = serde_json::to_value(request).unwrap();
        assert_eq!(canonical["workspacePath"], "/repo");
        assert_eq!(canonical["provider"], "codex");
        assert!(canonical.get("projectPath").is_none());
        assert!(serde_json::from_value::<CreateSessionRequest>(serde_json::json!({"title":"ignored"})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(serde_json::json!({"projectPath":"/a", "workspacePath":"/a"})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(serde_json::json!({"agentType":"codex", "provider":"codex"})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(serde_json::json!({"target":{"kind":"directory","path":"/repo","unknown":true}})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(serde_json::json!({"target":{"kind":"worktree","repo":"/repo","path":"/worktree","unknown":true}})).is_err());
    }

}
