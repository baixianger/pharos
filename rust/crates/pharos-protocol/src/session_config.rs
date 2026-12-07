//! Shared Session configuration, capabilities and same-Session control response.
use crate::session_lifecycle::SessionLifecycleCapabilities;
use serde::{Deserialize, Serialize};

/// A command actually advertised by the current native provider session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSessionCommand {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
}

/// `GET/PATCH /api/v1/sessions/{id}/config` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigView {
    pub session_id: String,
    /// Whether the configured adapter exposes any configuration at all.
    pub supported: bool,
    /// Field ids the adapter can read/write (`model`, `mode`, …).
    pub supported_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub models: Vec<String>,
    pub modes: Vec<ConfigModeOption>,
    pub capabilities: SessionCapabilities,
    /// None means the current native session has not exposed a command list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_commands: Option<Vec<NativeSessionCommand>>,
    /// True when writes are impossible (nothing to change, or view-only).
    pub readonly: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_config: Option<SessionInputConfig>,
}

/// Provider-reported options and the explicit next-turn selection, when known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInputConfig {
    /// The adapter can stage both fields together, all or none.
    #[serde(default)]
    pub supports_combined_model_and_effort: bool,
    pub model: InputConfigField,
    pub reasoning_effort: InputConfigField,
    pub approval_policy: InputConfigField,
    pub sandbox: InputConfigField,
    pub mode: InputConfigField,
    pub models: Vec<InputModelOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputConfigField {
    pub current: Option<String>,
    pub pending: Option<String>,
    pub options: Vec<String>,
    pub writable: bool,
    pub reason: Option<String>,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputModelOption {
    pub id: String,
    pub reasoning_efforts: Vec<String>,
    pub default_reasoning_effort: Option<String>,
}

impl SessionInputConfig {
    /// An absent capability report is unknown, not evidence that a provider lacks it.
    pub fn unavailable(reason: &str) -> Self {
        let field = || InputConfigField {
            current: None,
            pending: None,
            options: Vec::new(),
            writable: false,
            reason: Some(reason.to_owned()),
            scope: "nextTurn".to_owned(),
        };
        Self {
            supports_combined_model_and_effort: false,
            model: field(),
            reasoning_effort: field(),
            approval_policy: field(),
            sandbox: field(),
            mode: field(),
            models: Vec::new(),
        }
    }
}

impl SessionConfigView {
    /// Honest empty view for adapters that cannot report configuration.
    pub fn unsupported(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            supported: false,
            supported_fields: Vec::new(),
            model: None,
            mode: None,
            models: Vec::new(),
            modes: Vec::new(),
            capabilities: SessionCapabilities::default(),
            native_commands: None,
            readonly: true,
            input_config: None,
        }
    }
}

/// One selectable session mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigModeOption {
    pub value: String,
    pub name: String,
}

/// Honest capability flags surfaced to the UI (controls stay disabled when
/// false; the server answers explicit errors rather than pretending).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCapabilities {
    pub attachments: bool,
    pub commands: bool,
    pub stop: bool,
    pub revive: bool,
    #[serde(default)]
    pub lifecycle: SessionLifecycleCapabilities,
}

/// `POST /api/v1/sessions/{id}/stop|revive` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionControlResponse {
    pub ok: bool,
    pub session_id: String,
    pub status: String,
}
