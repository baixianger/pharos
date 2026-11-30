//! Owner-scoped remote observations. No fan-out, local fallback or polling.
//! Cache authority includes the paired endpoint, trust group and epoch; contact
//! time is stored separately and never becomes an observation sample time.

use async_trait::async_trait;
use axum::http::StatusCode;
use pharos_api::{
    HostDescriptor, MachineObservation, MachineSessionsResponse, MachineUsageSnapshot,
};
use pharos_protocol::host_machine::{
    HostMachineQuery, HostMachineQueryData, HostMachineQueryRequest, HostMachineQueryResponse,
};
use pharos_session::remote::session_summary_from_wire;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, RwLock},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    error::{ApiError, ApiResult},
    machine_discovery::{annotate_system_metrics, sample_observation, valid_imported_quota_window},
};

pub const MACHINE_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachinePeerBinding {
    pub owner: String,
    pub endpoint: String,
    pub trust_group: String,
    pub epoch: u64,
}

/// Classified transport outcomes; vendor messages/URLs/credentials never
/// enter the HTTP error or cache failure reason through this interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMachineFault {
    Unreachable,
    Refused,
    Invalid,
    Unavailable,
}

#[async_trait]
pub trait RemoteMachineSource: Send + Sync {
    fn binding(&self) -> &MachinePeerBinding;
    async fn query(
        &self,
        request: HostMachineQueryRequest,
    ) -> Result<HostMachineQueryResponse, RemoteMachineFault>;
}

struct OwnerSource {
    source: Arc<dyn RemoteMachineSource>,
    binding: String,
    requests: AsyncMutex<()>,
}

#[derive(Clone)]
struct Contact {
    reachable: bool,
    last_seen: Option<String>,
}

pub struct MachineObservationHub {
    sources: HashMap<String, OwnerSource>,
    store: Mutex<Connection>,
    contacts: RwLock<HashMap<String, Contact>>,
}

impl MachineObservationHub {
    /// Dedicated derived-observation database; never opens a vendor database
    /// or changes pairing records. Corrupt/unwritable stores fail explicitly.
    pub fn open(path: &Path, sources: Vec<Arc<dyn RemoteMachineSource>>) -> ApiResult<Self> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(store_error()),
        }
        let store = Connection::open(path).map_err(|_| store_error())?;
        store
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| store_error())?;
        store
            .execute_batch(
                "PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS machine_observations (
                binding TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL,
                PRIMARY KEY(binding, kind));
            CREATE TABLE IF NOT EXISTS machine_contacts (
                binding TEXT PRIMARY KEY NOT NULL, last_seen TEXT NOT NULL);",
            )
            .map_err(|_| store_error())?;
        let mut owners = HashMap::new();
        let mut contacts = HashMap::new();
        for source in sources {
            let peer = source.binding();
            HostMachineQueryRequest::new(&peer.owner, HostMachineQuery::Sessions {})
                .validate()
                .map_err(|_| ApiError::invalid_request("invalid remote machine owner"))?;
            if peer.owner.contains(':')
                || peer.endpoint.is_empty()
                || peer.trust_group.is_empty()
                || peer.epoch == 0
                || owners.contains_key(&peer.owner)
            {
                return Err(ApiError::invalid_request(
                    "invalid or duplicate paired machine source",
                ));
            }
            let binding = serde_json::to_string(peer).map_err(|_| store_error())?;
            let last_seen: Option<String> = store
                .query_row(
                    "SELECT last_seen FROM machine_contacts WHERE binding=?1",
                    [&binding],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|_| store_error())?;
            contacts.insert(
                peer.owner.clone(),
                Contact {
                    reachable: false,
                    last_seen,
                },
            );
            owners.insert(
                peer.owner.clone(),
                OwnerSource {
                    source,
                    binding,
                    requests: AsyncMutex::new(()),
                },
            );
        }
        Ok(Self {
            sources: owners,
            store: Mutex::new(store),
            contacts: RwLock::new(contacts),
        })
    }

    /// Registration or a persisted contact never establishes current liveness.
    pub fn contact(&self, owner: &str) -> Option<(bool, Option<String>)> {
        self.contacts.read().ok()?.get(owner).map(|c| {
            let recent = c
                .last_seen
                .as_deref()
                .and_then(|t| OffsetDateTime::parse(t, &Rfc3339).ok())
                .is_some_and(|t| {
                    (-5..=60).contains(&(OffsetDateTime::now_utc() - t).whole_seconds())
                });
            (c.reachable && recent, c.last_seen.clone())
        })
    }

    pub(crate) async fn sessions(
        &self,
        host: &HostDescriptor,
    ) -> ApiResult<MachineSessionsResponse> {
        let response = self.read(host, HostMachineQuery::Sessions {}).await?;
        let HostMachineQueryData::Sessions {
            machine_id,
            observation,
            inventory_stale,
            stale_providers,
            sessions,
        } = response.data
        else {
            return Err(invalid_response());
        };
        Ok(MachineSessionsResponse {
            total_sessions: None,
            machine_id,
            observation,
            inventory_stale,
            stale_providers,
            sessions: sessions
                .into_iter()
                .map(|s| session_summary_from_wire(&host.host_id, s))
                .collect(),
        })
    }

    pub(crate) async fn usage(
        &self,
        host: &HostDescriptor,
        refresh: bool,
    ) -> ApiResult<MachineUsageSnapshot> {
        let response = self.read(host, HostMachineQuery::Usage { refresh }).await?;
        let HostMachineQueryData::Usage { snapshot } = response.data else {
            return Err(invalid_response());
        };
        Ok(*snapshot)
    }

    async fn read(
        &self,
        host: &HostDescriptor,
        query: HostMachineQuery,
    ) -> ApiResult<HostMachineQueryResponse> {
        if host.is_this_host {
            return Err(ApiError::invalid_request(
                "remote reads require a remote owner",
            ));
        }
        let request = HostMachineQueryRequest::new(&host.host_id, query);
        let Some(owner) = self.sources.get(&host.host_id) else {
            return Ok(unavailable(host, &request, "owner_transport_not_connected"));
        };
        // Serialize this owner's reads so a late failure cannot overwrite a
        // newer successful contact from another query kind. Other owners run independently.
        let deadline = tokio::time::Instant::now() + MACHINE_QUERY_TIMEOUT;
        let _guard = tokio::time::timeout_at(deadline, owner.requests.lock())
            .await
            .map_err(|_| ApiError::Web {
                status: StatusCode::SERVICE_UNAVAILABLE,
                code: "ownerBusy",
                message: "owning-machine read is busy; retry later".into(),
                field: None,
            })?;
        let result = tokio::time::timeout_at(deadline, owner.source.query(request.clone()))
            .await
            .unwrap_or(Err(RemoteMachineFault::Unreachable))
            .and_then(|mut response| {
                response
                    .validate_for(&request)
                    .map_err(|_| RemoteMachineFault::Invalid)?;
                sanitize(&mut response);
                let body =
                    serde_json::to_string(&response).map_err(|_| RemoteMachineFault::Invalid)?;
                if body.len() > 16 * 1024 * 1024 {
                    return Err(RemoteMachineFault::Invalid);
                }
                Ok((response, body))
            });
        let kind = match request.query {
            HostMachineQuery::Sessions {} => "sessions",
            HostMachineQuery::Usage { .. } => "usage",
        };
        match result {
            Ok((mut response, body)) => {
                let now = now();
                {
                    let mut conn = self.store.lock().map_err(|_| store_error())?;
                    let tx = conn.transaction().map_err(|_| store_error())?;
                    tx.execute("INSERT INTO machine_observations(binding,kind,body) VALUES(?1,?2,?3) ON CONFLICT(binding,kind) DO UPDATE SET body=excluded.body", params![owner.binding, kind, body]).map_err(|_| store_error())?;
                    tx.execute("INSERT INTO machine_contacts(binding,last_seen) VALUES(?1,?2) ON CONFLICT(binding) DO UPDATE SET last_seen=excluded.last_seen", params![owner.binding, now]).map_err(|_| store_error())?;
                    tx.commit().map_err(|_| store_error())?;
                }
                self.record_contact(&host.host_id, true, Some(now))?;
                if let HostMachineQueryData::Usage { snapshot } = &mut response.data {
                    snapshot.reachable = true;
                }
                Ok(response)
            }
            Err(fault) => {
                let contacted = matches!(
                    fault,
                    RemoteMachineFault::Refused | RemoteMachineFault::Unavailable
                );
                let seen = contacted.then(now);
                if let Some(seen) = &seen {
                    self.store.lock().map_err(|_| store_error())?.execute("INSERT INTO machine_contacts(binding,last_seen) VALUES(?1,?2) ON CONFLICT(binding) DO UPDATE SET last_seen=excluded.last_seen", params![owner.binding, seen]).map_err(|_| store_error())?;
                }
                self.record_contact(&host.host_id, contacted, seen)?;
                if matches!(
                    fault,
                    RemoteMachineFault::Refused | RemoteMachineFault::Invalid
                ) {
                    self.store
                        .lock()
                        .map_err(|_| store_error())?
                        .execute(
                            "DELETE FROM machine_observations WHERE binding=?1",
                            [&owner.binding],
                        )
                        .map_err(|_| store_error())?;
                    return Err(if fault == RemoteMachineFault::Refused {
                        ApiError::Web {
                            status: StatusCode::FORBIDDEN,
                            code: "ownerAccessDenied",
                            message: "owning machine refused observation access".into(),
                            field: None,
                        }
                    } else {
                        invalid_response()
                    });
                }
                let reason = if contacted {
                    "owner_data_unavailable"
                } else {
                    "owner_unreachable"
                };
                let body: Option<String> = self
                    .store
                    .lock()
                    .map_err(|_| store_error())?
                    .query_row(
                        "SELECT body FROM machine_observations WHERE binding=?1 AND kind=?2",
                        params![owner.binding, kind],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|_| store_error())?;
                let Some(body) = body else {
                    let mut response = unavailable(host, &request, reason);
                    if let HostMachineQueryData::Usage { snapshot } = &mut response.data {
                        snapshot.reachable = contacted;
                    }
                    return Ok(response);
                };
                let mut response: HostMachineQueryResponse =
                    serde_json::from_str(&body).map_err(|_| store_error())?;
                response.validate_for(&request).map_err(|_| store_error())?;
                sanitize(&mut response);
                mark_stale(&mut response, reason, contacted);
                Ok(response)
            }
        }
    }

    fn record_contact(
        &self,
        owner: &str,
        reachable: bool,
        last_seen: Option<String>,
    ) -> ApiResult<()> {
        let mut contacts = self.contacts.write().map_err(|_| store_error())?;
        if let Some(contact) = contacts.get_mut(owner) {
            contact.reachable = reachable;
            if last_seen.is_some() {
                contact.last_seen = last_seen;
            }
        }
        Ok(())
    }
}

fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("UTC timestamp")
}
fn store_error() -> ApiError {
    ApiError::backend_error("machine observation cache unavailable or invalid")
}
fn invalid_response() -> ApiError {
    ApiError::Web {
        status: StatusCode::BAD_GATEWAY,
        code: "invalidOwnerObservation",
        message: "owning machine returned an invalid observation".into(),
        field: None,
    }
}
fn unknown(source: &str, reason: &str) -> MachineObservation {
    MachineObservation {
        status: "unavailable".into(),
        source: source.into(),
        sampled_at: None,
        reason: Some(reason.into()),
    }
}

fn unavailable(
    host: &HostDescriptor,
    request: &HostMachineQueryRequest,
    reason: &str,
) -> HostMachineQueryResponse {
    let observation = Some(unknown("owning_host_transport_unavailable", reason));
    let data = match request.query {
        HostMachineQuery::Sessions {} => HostMachineQueryData::Sessions {
            machine_id: host.host_id.clone(),
            observation,
            inventory_stale: true,
            stale_providers: vec![],
            sessions: vec![],
        },
        HostMachineQuery::Usage { .. } => HostMachineQueryData::Usage {
            snapshot: Box::new(MachineUsageSnapshot {
                observation,
                machine_id: host.host_id.clone(),
                display_name: host.display_name.clone(),
                reachable: false,
                updated_at: now(),
                providers: vec![],
                system_metrics: None,
            }),
        },
    };
    HostMachineQueryResponse::new(&host.host_id, data)
}

fn preserve_status(observation: &mut MachineObservation, original: Option<&MachineObservation>) {
    // A source that could not read an account has no sample time by design.
    // Keep its explicit failure reason after clearing all values. Supplied
    // malformed/future timestamps still use the caller's validation reason.
    if let Some(original) = original
        && original.status == "unavailable"
        && original.sampled_at.is_none()
        && observation.status == "unavailable"
        && original
            .reason
            .as_deref()
            .is_some_and(|reason| !reason.trim().is_empty())
    {
        observation.reason.clone_from(&original.reason);
        return;
    }
    if observation.status != "unavailable"
        && let Some(original) = original
        && (original.status == "stale"
            || (original.status == "partial"
                && matches!(observation.status.as_str(), "available" | "partial")))
    {
        observation.status.clone_from(&original.status);
        observation.reason.clone_from(&original.reason);
    }
}

/// Validate source values again at read time so a cached sample ages without
/// polling. Missing/invalid metadata is unknown, not newly available.
fn sanitize(response: &mut HostMachineQueryResponse) {
    match &mut response.data {
        HostMachineQueryData::Sessions {
            observation,
            inventory_stale,
            sessions,
            ..
        } => {
            let original = observation.clone();
            let mut checked = sample_observation(
                original
                    .as_ref()
                    .map_or("remote_owner_inventory", |o| &o.source),
                original.as_ref().and_then(|o| o.sampled_at.as_deref()),
                true,
                *inventory_stale,
            );
            if original
                .as_ref()
                .is_some_and(|o| !matches!(o.status.as_str(), "available" | "partial" | "stale"))
            {
                checked.status = "unavailable".into();
            }
            preserve_status(&mut checked, original.as_ref());
            *inventory_stale |= checked.status != "available";
            if *inventory_stale {
                for session in sessions {
                    session.inventory_stale = Some(true);
                }
            }
            *observation = Some(checked);
        }
        HostMachineQueryData::Usage { snapshot } => {
            if let Some(metrics) = &mut snapshot.system_metrics {
                let original = metrics.observation.clone();
                let source = original
                    .as_ref()
                    .map_or("remote_owner_hardware", |o| &o.source)
                    .to_owned();
                let valid = original.as_ref().is_some_and(|o| {
                    matches!(o.status.as_str(), "available" | "partial" | "stale")
                        && o.sampled_at == metrics.sampled_at
                });
                if !valid {
                    let sampled_at = metrics.sampled_at.clone();
                    *metrics = pharos_api::MachineSystemMetrics {
                        sampled_at,
                        observation: Some(unknown(
                            &source,
                            "owner_sample_metadata_missing_or_inconsistent",
                        )),
                        ..Default::default()
                    };
                } else {
                    annotate_system_metrics(metrics, &source);
                    if let Some(observation) = &mut metrics.observation {
                        preserve_status(observation, original.as_ref());
                    }
                }
            }
            for provider in &mut snapshot.providers {
                if provider.error.is_some() {
                    provider.error = Some("owning_host_provider_reported_error".into());
                }
                let original = provider.observation.clone();
                let before = provider.windows.len();
                provider.windows.retain(valid_imported_quota_window);
                let mut checked = sample_observation(
                    original
                        .as_ref()
                        .map_or("remote_owner_provider", |o| &o.source),
                    original.as_ref().and_then(|o| o.sampled_at.as_deref()),
                    true,
                    before != provider.windows.len(),
                );
                if original
                    .as_ref()
                    .is_none_or(|o| !matches!(o.status.as_str(), "available" | "partial" | "stale"))
                    || checked.status == "unavailable"
                {
                    provider.windows.clear();
                    provider.balance = None;
                    provider.tokens_used = None;
                    provider.logged_in = None;
                    checked.status = "unavailable".into();
                }
                preserve_status(&mut checked, original.as_ref());
                provider.observation = Some(checked);
            }
            let incomplete = snapshot
                .providers
                .iter()
                .filter_map(|p| p.observation.as_ref())
                .chain(
                    snapshot
                        .system_metrics
                        .iter()
                        .filter_map(|m| m.observation.as_ref()),
                )
                .any(|o| o.status != "available");
            let observation = snapshot
                .observation
                .get_or_insert_with(|| unknown("remote_owner_usage", "owner_metadata_missing"));
            if incomplete && observation.status == "available" {
                observation.status = "partial".into();
            }
        }
    }
}

fn stale(observation: &mut Option<MachineObservation>, reason: &str) {
    let observation = observation.get_or_insert_with(|| unknown("remote_owner_cache", reason));
    if observation.status != "unavailable" {
        observation.status = "stale".into();
    }
    observation.reason = Some(reason.into());
}
fn mark_stale(response: &mut HostMachineQueryResponse, reason: &str, reachable: bool) {
    match &mut response.data {
        HostMachineQueryData::Sessions {
            observation,
            inventory_stale,
            sessions,
            ..
        } => {
            stale(observation, reason);
            *inventory_stale = true;
            for session in sessions {
                session.inventory_stale = Some(true);
            }
        }
        HostMachineQueryData::Usage { snapshot } => {
            snapshot.reachable = reachable;
            stale(&mut snapshot.observation, reason);
            for provider in &mut snapshot.providers {
                stale(&mut provider.observation, reason);
                provider.status = if reachable { "stale" } else { "unreachable" }.into();
            }
            if let Some(metrics) = &mut snapshot.system_metrics {
                stale(&mut metrics.observation, reason);
            }
        }
    }
}
