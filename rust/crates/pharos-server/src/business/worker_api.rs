//! Public node-worker interface over the checked PostgreSQL worker scope.
//! The caller must already hold a node credential; no pool or proof escapes.
use super::{host_seam::HumanBusinessError, worker_seam::PgWorkerCapability};
use crate::{TenantId, identity::PgIdentityStore};
#[derive(Clone, Debug)]
pub struct PgWorkerCommand {
    pub node_id: String,
    pub operation_id: String,
    pub channel_id: String,
    pub thread_id: String,
    pub session_ref: String,
    pub project_ref: Option<String>,
    pub grant_id: String,
    pub grant_revision: i64,
    pub lease_epoch: i64,
    pub lease_expires_at_ms: i64,
    pub objective: String,
}
impl PgWorkerCommand {
    /// The wire body shared by the claim endpoint and the stream Dispatch frame.
    pub fn wire(&self) -> serde_json::Value {
        serde_json::json!({
            "operationId": self.operation_id,
            "attemptId": self.operation_id,
            "threadId": self.thread_id,
            "channelId": self.channel_id,
            "grantId": self.grant_id,
            "grantRevision": self.grant_revision,
            "sessionRef": self.session_ref,
            "projectRef": self.project_ref,
            "leaseEpoch": self.lease_epoch,
            "leaseExpiresAt": self.lease_expires_at_ms,
            "nodeId": self.node_id,
            "operation": "session.send",
            "objective": self.objective,
        })
    }
}
pub struct PgWorkerSession(PgWorkerCapability);
fn denied(_: crate::nodes::NodeError) -> HumanBusinessError {
    HumanBusinessError::Denied
}
impl PgWorkerSession {
    pub async fn open(
        identity: &PgIdentityStore,
        tenant: &TenantId,
        token: &str,
    ) -> Result<Self, HumanBusinessError> {
        let nodes = crate::nodes::PgNodeAuthority::open(identity)
            .await
            .map_err(|_| HumanBusinessError::Unavailable)?;
        let proof = nodes.credential_proof(token).await.map_err(denied)?;
        Ok(Self(PgWorkerCapability::open(identity, tenant, proof).await?))
    }
    pub async fn claim(&self) -> Result<Option<PgWorkerCommand>, HumanBusinessError> {
        Ok(self.0.claim().await?.map(|c| PgWorkerCommand {
            node_id: c.node_id,
            operation_id: c.operation_id,
            channel_id: c.channel_id,
            thread_id: c.thread_id,
            session_ref: c.session_ref,
            project_ref: c.project_ref,
            grant_id: c.grant_id,
            grant_revision: c.grant_revision,
            lease_epoch: c.lease_epoch,
            lease_expires_at_ms: c.lease_expires.saturating_mul(1000),
            objective: c.objective,
        }))
    }
    /// Node-side grant advertisement/refresh on its own credential. Expiry is
    /// a Unix second value, matching the worker grant store.
    pub async fn publish_grant(
        &self,
        channel: &str,
        grant: &str,
        session: &str,
        project: Option<&str>,
        expires_unix: i64,
        revision: i64,
        enabled: bool,
    ) -> Result<(), HumanBusinessError> {
        Ok(self.0.publish_grant(channel, grant, session, project, expires_unix, revision, enabled).await?)
    }
    pub async fn receipt(
        &self,
        operation: &str,
        epoch: i64,
        kind: &str,
        result: Option<&str>,
    ) -> Result<i64, HumanBusinessError> {
        Ok(self.0.receipt(operation, epoch, kind, result).await?.saturating_mul(1000))
    }
}
