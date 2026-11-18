//! Owning-machine observation authorization, independent of socket binding.
//! Production supplies the TLS-authenticated endpoint ID, never a body claim.

use std::{future::Future, pin::Pin, sync::Arc};

use pharos_protocol::host_machine::{HostMachineQueryRequest, HostMachineQueryResponse};
use pharos_protocol::{ReplicaRpcDisposition, ReplicaRpcOperation};

use crate::{HostSessionFault, ReplicaRpcHeader};

pub type HostMachineFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HostMachineQueryResponse, HostSessionFault>> + Send + 'a>>;

/// Async because the owning host may await its local Magpie gateway. Existing
/// synchronous Session actions stay on their existing application interface.
pub trait HostMachineHandler: Send + Sync {
    fn query(&self, request: HostMachineQueryRequest) -> HostMachineFuture<'_>;
}

pub struct HostMachineService {
    owner: String,
    trust_group: String,
    epoch: u64,
    paired_endpoints: Vec<String>,
    handler: Option<Arc<dyn HostMachineHandler>>,
}

impl HostMachineService {
    pub fn new(
        owner: String,
        trust_group: String,
        epoch: u64,
        paired_endpoints: Vec<String>,
        handler: Option<Arc<dyn HostMachineHandler>>,
    ) -> Self {
        Self {
            owner,
            trust_group,
            epoch,
            paired_endpoints,
            handler,
        }
    }

    pub fn is_supported(&self) -> bool {
        self.handler.is_some()
    }

    /// A missing/empty paired-peer list fails closed. This new read surface
    /// deliberately does not inherit the legacy group-only Session fallback.
    pub async fn query(
        &self,
        authenticated_endpoint: &str,
        header: &ReplicaRpcHeader,
        request: HostMachineQueryRequest,
    ) -> Result<HostMachineQueryResponse, HostSessionFault> {
        if header.trust_group_id != self.trust_group
            || header.membership_epoch != self.epoch
            || !self
                .paired_endpoints
                .iter()
                .any(|id| id == authenticated_endpoint)
        {
            return Err(HostSessionFault::Unauthorized(
                "machine query requires a current paired peer".into(),
            ));
        }
        if header.version != 1
            || header.operation != ReplicaRpcOperation::HostMachineQuery
            || header.disposition != ReplicaRpcDisposition::Request
            || header.error_code.is_some()
        {
            return Err(HostSessionFault::InvalidRequest(
                "invalid machine request envelope".into(),
            ));
        }
        request
            .validate()
            .map_err(|e| HostSessionFault::InvalidRequest(e.message))?;
        if request.host_device_id != self.owner {
            return Err(HostSessionFault::InvalidRequest(
                "machine query targets another owner".into(),
            ));
        }
        let handler = self.handler.as_ref().ok_or_else(|| {
            HostSessionFault::Unsupported("owning-machine observations are not configured".into())
        })?;
        let response = handler.query(request.clone()).await?;
        response.validate_for(&request).map_err(|_| {
            HostSessionFault::Internal("invalid owning-machine observation response".into())
        })?;
        Ok(response)
    }
}
