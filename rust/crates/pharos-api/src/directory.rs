//! Explicitly published tenant directory metadata.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresenceInput {
    pub display_name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionInput {
    pub name: String,
    #[serde(deserialize_with = "required_nullable")]
    pub provider_type: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub project_ref: Option<String>,
    pub channel_ids: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryNode {
    pub node_id: String,
    pub display_name: String,
    pub owner_principal_id: String,
    pub presence: &'static str,
    pub last_seen_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectorySession {
    pub session_ref: String,
    pub node_id: String,
    pub name: String,
    pub provider_type: Option<String>,
    pub project_ref: Option<String>,
    pub owner_principal_id: String,
    pub channel_ids: Vec<String>,
    pub presence: &'static str,
    pub last_seen_at: Option<i64>,
}

fn required_nullable<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}
