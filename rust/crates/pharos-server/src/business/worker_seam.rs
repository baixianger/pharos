//! Unmounted worker interface; no caller can construct a Node proof.
use super::{host_seam::HumanBusinessError,store::{WorkerCommand,WorkerScope}};
use crate::{identity::PgIdentityStore,nodes::pg_node::PgNodeProof,TenantId};

pub(crate) struct PgWorkerCapability(WorkerScope);
impl PgWorkerCapability {
    pub(crate) async fn open(identity:&PgIdentityStore,tenant:&TenantId,proof:PgNodeProof)->Result<Self,HumanBusinessError>{
        Ok(Self(WorkerScope::open(identity,tenant,proof).await?))
    }
    pub(crate) async fn publish_grant(&self,ch:&str,id:&str,session:&str,project:Option<&str>,expires:i64,revision:i64,enabled:bool)->Result<(),HumanBusinessError>{
        Ok(self.0.publish_grant(ch,id,session,project,expires,revision,enabled).await?)
    }
    pub(crate) async fn claim(&self)->Result<Option<WorkerCommand>,HumanBusinessError>{Ok(self.0.claim().await?)}
    pub(crate) async fn receipt(&self,operation:&str,epoch:i64,kind:&str,result:Option<&str>)->Result<i64,HumanBusinessError>{
        Ok(self.0.receipt(operation,epoch,kind,result).await?)
    }
}
