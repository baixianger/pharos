//! Machine inventory, agent presence, directory browse, and new-session intent
//! domain contracts (REPORT §11.4, P8/P9).

use serde::{Deserialize, Serialize};

/// Stable mesh / local host identifier.
pub type HostId = String;

/// One registered Pharos host and its observed agent presence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDescriptor {
    pub host_id: HostId,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub is_this_host: bool,
    #[serde(default)]
    pub agents: Vec<AgentPresence>,
}

/// Independent installation, authentication, and capability status for one agent
/// CLI on a specific host (never carries secret token values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPresence {
    pub provider: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub logged_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub probe: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub is_git_repo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryListing {
    pub path: String,
    pub home: String,
    #[serde(default)]
    pub crumbs: Vec<DirectoryEntry>,
    #[serde(default)]
    pub entries: Vec<DirectoryEntry>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktree {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default)]
    pub linked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum NewSessionTarget {
    Directory {
        path: String,
    },
    #[serde(rename_all = "camelCase")]
    Worktree {
        repo: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_name: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionIntent {
    pub host_id: HostId,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub target: NewSessionTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResult {
    pub session_id: String,
    pub host_id: HostId,
    pub provider: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<GitWorktree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
}

/// One time-window quota bucket (e.g. `"5h"` or `"Week"`) on a machine for an agent platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MachineUsageWindow {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_pool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

/// Provenance and freshness of one machine data section. Missing metadata is unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineObservation {
    /// `available`, `partial`, `stale`, or `unavailable`; absence is unknown.
    pub status: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Usage & status for a single platform/account on one specific machine (never carries secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineProviderUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<MachineObservation>,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Upstream account allowance kind: subscription, plan or balance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub installed: bool,
    /// Account authentication at the observation time; absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logged_in: Option<bool>,
    /// `"connected" | "not_logged_in" | "not_installed" | "stale" | "unreachable" | "unavailable"`
    pub status: String,
    #[serde(default)]
    pub windows: Vec<MachineUsageWindow>,
    /// Absent when Sessions cannot be attributed to this particular account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// On-demand hardware utilization snapshot for one host (`GET /api/v1/machines/{hostId}/usage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MachineSystemMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<MachineObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    /// Actual elapsed window for an interval CPU measurement; absent means
    /// the source has not supplied its measurement semantics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_sample_window_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_at: Option<String>,
}

/// Per-machine platform usage snapshot (`GET /api/v1/machines/{hostId}/usage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineUsageSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<MachineObservation>,
    pub machine_id: String,
    pub display_name: String,
    pub reachable: bool,
    pub updated_at: String,
    #[serde(default)]
    pub providers: Vec<MachineProviderUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_metrics: Option<MachineSystemMetrics>,
}

/// One project location discovered on a Node (ADR-0003: passive archival by Git remote).
///
/// Derived only from directories agent sessions already ran in; Node never walks `$HOME`.
/// `remoteKey` is the credential-free, normalized Git remote (`host/owner/repo`) used to group
/// locations across machines; `remoteUrl` never carries userinfo. Display-only metadata: it does
/// not register the location in a tenant, prove ownership or grant execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProject {
    /// Absolute path: the Git worktree root, or the session directory when not in a repository.
    pub path: String,
    /// Last path component, for display.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `git` (repository root), `worktree` (linked worktree) or `folder` (no repository).
    pub kind: String,
    pub session_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_types: Vec<String>,
}

/// Discovered projects on one machine (`GET /api/v1/machines/{hostId}/projects`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineProjectsSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<MachineObservation>,
    pub machine_id: String,
    #[serde(default)]
    pub projects: Vec<DiscoveredProject>,
}

#[cfg(test)]
mod machine_observation_tests {
    use super::*;

    #[test]
    fn legacy_machine_payloads_keep_missing_observation_unknown() {
        let legacy = serde_json::json!({"machineId":"local","displayName":"Local","reachable":true,"updatedAt":"2026-11-17T00:00:00Z"});
        let snapshot: MachineUsageSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(snapshot.observation.is_none());
        assert!(
            !serde_json::to_value(snapshot)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("observation")
        );
        let metrics: MachineSystemMetrics = serde_json::from_str("{}").unwrap();
        assert!(metrics.observation.is_none());
    }
}
