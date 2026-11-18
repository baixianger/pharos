//! Read-only owning-machine observations over the existing authenticated mesh.
//! The request names exactly one owner. A usage refresh is on demand; a
//! Sessions query never refreshes quota or samples hardware as a side effect.

use serde::{Deserialize, Serialize};

use crate::host_session::{
    HostSessionErrorBody, HostSessionSummary, MAX_LISTED_SESSIONS, validate_identifier,
};
use crate::session_intent::{MachineObservation, MachineUsageSnapshot};

pub const QUERY_VERSION: u32 = 1;
pub const QUERY_CAPABILITY: &str = "host-machine-query-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostMachineQuery {
    Sessions {},
    Usage { refresh: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostMachineQueryRequest {
    pub payload_version: u32,
    pub host_device_id: String,
    pub query: HostMachineQuery,
}

impl HostMachineQueryRequest {
    pub fn new(host_device_id: impl Into<String>, query: HostMachineQuery) -> Self {
        Self {
            payload_version: QUERY_VERSION,
            host_device_id: host_device_id.into(),
            query,
        }
    }

    pub fn validate(&self) -> Result<(), HostSessionErrorBody> {
        if self.payload_version != QUERY_VERSION {
            return Err(HostSessionErrorBody::invalid(
                "unsupported machine query payloadVersion",
            ));
        }
        validate_identifier("hostDeviceId", &self.host_device_id)?;
        if self.host_device_id == "local" {
            return Err(HostSessionErrorBody::invalid(
                "machine queries require a canonical owner",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostMachineQueryResponse {
    pub payload_version: u32,
    pub host_device_id: String,
    pub data: HostMachineQueryData,
}

/// Shares the canonical usage DTO. Inventory uses the Session wire mirror
/// because the protocol crate cannot depend on the higher-level API crate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostMachineQueryData {
    Sessions {
        machine_id: String,
        observation: Option<MachineObservation>,
        inventory_stale: bool,
        stale_providers: Vec<String>,
        sessions: Vec<HostSessionSummary>,
    },
    Usage {
        snapshot: Box<MachineUsageSnapshot>,
    },
}

impl HostMachineQueryResponse {
    pub fn new(host_device_id: impl Into<String>, data: HostMachineQueryData) -> Self {
        Self {
            payload_version: QUERY_VERSION,
            host_device_id: host_device_id.into(),
            data,
        }
    }

    /// Bind a decoded response to the exact request before caching or exposing
    /// it. Transport correlation and the authenticated endpoint are checked by
    /// ReplicaHandle separately. No response receipt time replaces source time.
    pub fn validate_for(
        &self,
        request: &HostMachineQueryRequest,
    ) -> Result<(), HostSessionErrorBody> {
        request.validate()?;
        if self.payload_version != QUERY_VERSION || self.host_device_id != request.host_device_id {
            return Err(HostSessionErrorBody::invalid(
                "machine response version or owner mismatch",
            ));
        }
        match (&request.query, &self.data) {
            (
                HostMachineQuery::Sessions {},
                HostMachineQueryData::Sessions {
                    machine_id,
                    sessions,
                    ..
                },
            ) => {
                if machine_id != &request.host_device_id || sessions.len() > MAX_LISTED_SESSIONS {
                    return Err(HostSessionErrorBody::invalid(
                        "invalid machine inventory owner or size",
                    ));
                }
                for session in sessions {
                    validate_identifier("sessionId", &session.session_id)?;
                    // The owner serves its local inventory, never a peer's
                    // inventory or an already-prefixed aggregated Session.
                    if session.machine_id != request.host_device_id
                        || session.session_id.starts_with("peer:")
                    {
                        return Err(HostSessionErrorBody::invalid(
                            "foreign Session in machine inventory",
                        ));
                    }
                }
            }
            (HostMachineQuery::Usage { .. }, HostMachineQueryData::Usage { snapshot }) => {
                if snapshot.machine_id != request.host_device_id {
                    return Err(HostSessionErrorBody::invalid("foreign machine usage owner"));
                }
            }
            _ => {
                return Err(HostSessionErrorBody::invalid(
                    "machine response does not match query",
                ));
            }
        }
        Ok(())
    }
}
