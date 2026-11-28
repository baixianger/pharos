//! Owner-local Machine inventory pages. Provider completeness is independent
//! of whether the current snapshot has another page.
use crate::{MachineObservation, SessionSummary};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerMachineSessionsPage {
    pub machine_id: String,
    pub snapshot_id: String,
    pub as_of: String,
    pub next_cursor: Option<String>,
    pub source_complete: bool,
    pub observation: Option<MachineObservation>,
    pub inventory_stale: bool,
    pub stale_providers: Vec<String>,
    pub sessions: Vec<SessionSummary>,
}
