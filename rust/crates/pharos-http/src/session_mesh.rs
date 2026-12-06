//! Owning-host bridge over the existing HTTP Session service.
//! Replica dispatch invokes this synchronous hook on a blocking worker; the
//! captured runtime polls local async services without blocking the mesh reactor.
use crate::services::SessionService;
use pharos_api::{
    HostDescriptor, PharosApiError, ResolveApprovalRequest, SendSessionMessageRequest,
    SessionLifecycleRequest, SessionLifecycleResponse, SessionSummary, SteerSessionRequest,
};
use pharos_mesh::{HostSessionFault, HostSessionHandler};
use pharos_protocol::host_session::{
    HostSessionActionPayload, HostSessionActionRequest, HostSessionActionResponse,
    HostSessionActivityItem, HostSessionQueryData, HostSessionQueryKind, HostSessionQueryRequest,
    HostSessionQueryResponse,
};
use pharos_session::{
    ArchivedFilter, LifecycleStore, SessionError,
    remote::{approval_decision_from_wire, session_summary_to_wire, turn_to_wire},
};
use std::sync::Arc;

pub(crate) struct SessionOwnerHandler {
    owner: HostDescriptor,
    local: Arc<dyn SessionService>,
    lifecycle: Arc<LifecycleStore>,
    runtime: tokio::runtime::Handle,
}
impl SessionOwnerHandler {
    pub(crate) fn new(
        owner: HostDescriptor,
        local: Arc<dyn SessionService>,
        lifecycle: Arc<LifecycleStore>,
    ) -> Self {
        Self {
            owner,
            local,
            lifecycle,
            runtime: tokio::runtime::Handle::current(),
        }
    }
    fn validate_owner(&self, owner: &str, session: Option<&str>) -> Result<(), HostSessionFault> {
        if owner != self.owner.host_id
            || !self.owner.is_this_host
            || session.is_some_and(|s| s.starts_with("peer:"))
        {
            return Err(HostSessionFault::InvalidRequest(
                "Session request targets another owner".into(),
            ));
        }
        Ok(())
    }
    async fn validate_known_target(&self, id: &str) -> Result<(), HostSessionFault> {
        match self.summary(id).await {
            Ok(_) => Ok(()),
            Err(HostSessionFault::UnknownSession(_)) => {
                // Only read-only config and explicit recovery call this seam.
                // Reuse stored owner identity; the local service still decides
                // configuration and provider/read-only recovery capability.
                let record = self
                    .lifecycle
                    .resolve_discovered_session(id)
                    .map_err(|error| match error {
                        SessionError::InvalidRequest(message) => {
                            HostSessionFault::InvalidRequest(message)
                        }
                        other => HostSessionFault::Internal(other.to_string()),
                    })?
                    .ok_or_else(|| HostSessionFault::UnknownSession(id.to_owned()))?;
                if record.machine_id != self.owner.host_id
                    && record.machine_id != "local"
                    && self.owner.hostname.as_deref() != Some(record.machine_id.as_str())
                {
                    return Err(HostSessionFault::InvalidRequest(
                        "discovered Session belongs to another owner".into(),
                    ));
                }
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    async fn summary(&self, id: &str) -> Result<SessionSummary, HostSessionFault> {
        let mut value = self.local.get_session(id).await.map_err(fault)?;
        if value.machine_id != self.owner.host_id
            && value.machine_id != "local"
            && self.owner.hostname.as_deref() != Some(value.machine_id.as_str())
        {
            return Err(HostSessionFault::InvalidRequest(
                "Session belongs to another owner".into(),
            ));
        }
        value.machine_id.clone_from(&self.owner.host_id);
        Ok(value)
    }
}
impl HostSessionHandler for SessionOwnerHandler {
    fn supports_session_control(&self) -> bool {
        true
    }
    fn query(
        &self,
        request: HostSessionQueryRequest,
    ) -> Result<HostSessionQueryResponse, HostSessionFault> {
        request
            .validate()
            .map_err(|e| HostSessionFault::InvalidRequest(e.message))?;
        self.validate_owner(&request.host_device_id, request.session_id.as_deref())?;
        self.runtime.block_on(async {
            let data = match request.query_kind {
                HostSessionQueryKind::SessionConfig => {
                    let id = request.session_id.as_deref().unwrap();
                    self.validate_known_target(id).await?;
                    let config = self.local.session_config(id).await.map_err(fault)?;
                    if config.session_id != id {
                        return Err(HostSessionFault::Internal(
                            "configuration returned another Session identity".into(),
                        ));
                    }
                    HostSessionQueryData::Config { config }
                }
                HostSessionQueryKind::ListSessions => {
                    let values = self
                        .local
                        .list_sessions_for_machine(&self.owner, ArchivedFilter::IncludeArchived)
                        .await
                        .map_err(fault)?;
                    HostSessionQueryData::Sessions {
                        sessions: values.iter().map(session_summary_to_wire).collect(),
                    }
                }
                HostSessionQueryKind::GetSession => {
                    let value = self.summary(request.session_id.as_deref().unwrap()).await?;
                    HostSessionQueryData::Session {
                        session: session_summary_to_wire(&value),
                    }
                }
                HostSessionQueryKind::SessionHistory => {
                    let id = request.session_id.as_deref().unwrap();
                    self.validate_known_target(id).await?;
                    let values = self.local.list_history(id).await.map_err(fault)?;
                    HostSessionQueryData::History {
                        turns: values.iter().map(turn_to_wire).collect(),
                    }
                }
            };
            Ok(HostSessionQueryResponse::new(
                request.host_device_id,
                request.query_kind,
                data,
            ))
        })
    }
    fn action(
        &self,
        request: HostSessionActionRequest,
    ) -> Result<HostSessionActionResponse, HostSessionFault> {
        request
            .validate()
            .map_err(|e| HostSessionFault::InvalidRequest(e.message))?;
        self.validate_owner(&request.host_device_id, Some(&request.session_id))?;
        self.runtime.block_on(async {
            if matches!(&request.action, HostSessionActionPayload::Revive) {
                self.validate_known_target(&request.session_id).await?;
            } else {
                self.summary(&request.session_id).await?;
            }
            let mut response = HostSessionActionResponse::new(
                &request.action_id,
                &request.host_device_id,
                &request.session_id,
            );
            match request.action {
                HostSessionActionPayload::NativeCommand { text, request_id } => {
                    if request_id != request.idempotency_key {
                        return Err(HostSessionFault::InvalidRequest("native command request ID must match idempotency key".into()));
                    }
                    let value = self.local.send_native_command(&request.session_id,
                        SendSessionMessageRequest { text, request_id: Some(request_id) }).await.map_err(fault)?;
                    response.turn = Some(turn_to_wire(&value));
                }
                HostSessionActionPayload::SendMessage { text, request_id } => {
                    let value = self
                        .local
                        .send_message(
                            &request.session_id,
                            SendSessionMessageRequest {
                                text,
                                request_id: Some(
                                    request_id.unwrap_or_else(|| request.idempotency_key.clone()),
                                ),
                            },
                        )
                        .await
                        .map_err(fault)?;
                    response.turn = Some(turn_to_wire(&value));
                }
                HostSessionActionPayload::Steer { text } => self
                    .local
                    .steer(&request.session_id, SteerSessionRequest { text })
                    .await
                    .map_err(fault)?,
                HostSessionActionPayload::ResolveApproval {
                    approval_id,
                    decision,
                } => self
                    .local
                    .resolve_approval(
                        &request.session_id,
                        ResolveApprovalRequest {
                            approval_id,
                            decision: approval_decision_from_wire(decision),
                        },
                    )
                    .await
                    .map_err(fault)?,
                HostSessionActionPayload::Archive { stop_activity } => {
                    let value = self
                        .local
                        .archive_session(
                            &request.session_id,
                            lifecycle(
                                &request.session_id,
                                &request.idempotency_key,
                                pharos_api::SessionLifecycleAction::Archive,
                                stop_activity,
                                None,
                            ),
                        )
                        .await
                        .map_err(fault)?;
                    apply_lifecycle(&mut response, value);
                }
                HostSessionActionPayload::Restore => {
                    let value = self
                        .local
                        .restore_session(
                            &request.session_id,
                            lifecycle(
                                &request.session_id,
                                &request.idempotency_key,
                                pharos_api::SessionLifecycleAction::Restore,
                                false,
                                None,
                            ),
                        )
                        .await
                        .map_err(fault)?;
                    apply_lifecycle(&mut response, value);
                }
                HostSessionActionPayload::Delete { confirm_session_id } => {
                    let value = self
                        .local
                        .delete_session(
                            &request.session_id,
                            lifecycle(
                                &request.session_id,
                                &request.idempotency_key,
                                pharos_api::SessionLifecycleAction::Delete,
                                false,
                                Some(confirm_session_id),
                            ),
                        )
                        .await
                        .map_err(fault)?;
                    apply_lifecycle(&mut response, value);
                }
                HostSessionActionPayload::Stop { force: true } => {
                    return Err(HostSessionFault::Unsupported(
                        "forced remote stop is not supported".into(),
                    ));
                }
                HostSessionActionPayload::Stop { force: false } => {
                    response.control = Some(
                        self.local
                            .stop_session(&request.session_id)
                            .await
                            .map_err(fault)?,
                    );
                }
                HostSessionActionPayload::Revive => {
                    response.control = Some(
                        self.local
                            .revive_session(&request.session_id)
                            .await
                            .map_err(fault)?,
                    );
                }
            }
            Ok(response)
        })
    }
}
fn lifecycle(
    id: &str,
    key: &str,
    action: pharos_api::SessionLifecycleAction,
    stop_activity: bool,
    confirm_session_id: Option<String>,
) -> SessionLifecycleRequest {
    SessionLifecycleRequest {
        payload_version: pharos_api::LIFECYCLE_VERSION,
        session_id: id.into(),
        action,
        idempotency_key: key.into(),
        stop_activity,
        confirm_session_id,
    }
}
fn apply_lifecycle(response: &mut HostSessionActionResponse, value: SessionLifecycleResponse) {
    response.archived = Some(value.archived);
    response.deleted = Some(value.deleted);
    response.archived_session_ids = value.archived_session_ids;
    response.activity = value.activity.map(|items| {
        items
            .into_iter()
            .map(|v| HostSessionActivityItem {
                kind: v.kind,
                id: v.id,
                label: v.label,
            })
            .collect()
    });
}
fn fault(error: PharosApiError) -> HostSessionFault {
    match error {
        PharosApiError::SessionNotFound { id } => HostSessionFault::UnknownSession(id),
        PharosApiError::InvalidRequest { message } => HostSessionFault::InvalidRequest(message),
        PharosApiError::Conflict { message }
            if message.starts_with(crate::services::SESSION_ACTIVE_PREFIX) =>
        {
            HostSessionFault::SessionActive(message)
        }
        PharosApiError::Conflict { message } => HostSessionFault::InvalidRequest(message),
        PharosApiError::OperationFailed { message }
            if message.starts_with(crate::services::UNSUPPORTED_OPERATION_PREFIX) =>
        {
            HostSessionFault::Unsupported(message)
        }
        PharosApiError::OperationFailed { message }
        | PharosApiError::ConnectionFailed { message } => {
            HostSessionFault::AdapterUnavailable(message)
        }
        PharosApiError::BackendUnreachable { reason, .. } => {
            HostSessionFault::AdapterUnavailable(reason)
        }
        other => HostSessionFault::Internal(format!("{other:?}")),
    }
}

#[cfg(test)]
mod native_command_tests {
    use super::*;
    use crate::services::{fake::FakeSessionService, EventBus};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn owner_rejects_mismatched_command_receipt_before_delivery() {
        let local: Arc<dyn SessionService> = Arc::new(FakeSessionService::new(EventBus::new(8)));
        let session = local.list_sessions().await.unwrap().remove(0);
        let before = local.list_history(&session.session_id).await.unwrap();
        let state = crate::AppState::new(
            Arc::new(crate::SqliteChatStore::open_in_memory().unwrap()), local.clone(), EventBus::new(8));
        let mut owner = state.hosts.get_host("local").unwrap();
        owner.host_id = session.machine_id.clone();
        let handler = SessionOwnerHandler::new(owner.clone(), local.clone(), Arc::new(LifecycleStore::open_in_memory().unwrap()));
        let request = HostSessionActionRequest::new("action", &owner.host_id, &session.session_id, "receipt-a",
            HostSessionActionPayload::NativeCommand { text: "/compact".into(), request_id: "receipt-b".into() });
        let error = tokio::task::spawn_blocking(move || handler.action(request)).await.unwrap().unwrap_err();
        assert!(matches!(error, HostSessionFault::InvalidRequest(_)));
        assert_eq!(local.list_history(&session.session_id).await.unwrap().len(), before.len());
    }
}
