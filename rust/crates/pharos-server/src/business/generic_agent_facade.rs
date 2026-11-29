//! Closed generic Agent capabilities. No database connection or raw actor escapes.
use super::{HumanBusinessError,store::{Actor,generic_agent_registry::{GenericAgentProof,GenericAgentRegistry}}};
use crate::{TenantId,identity::{PgAuthenticatedSession,PgIdentityStore}};
use zeroize::Zeroizing;

pub struct GenericAgentOwner { registry: GenericAgentRegistry, actor: Actor }
pub struct GenericAgentSession { registry: GenericAgentRegistry, proof: GenericAgentProof }

impl GenericAgentOwner {
    pub async fn open(identity:&PgIdentityStore,tenant:&TenantId,session:&PgAuthenticatedSession)->Result<Self,HumanBusinessError>{
        let (registry,actor)=GenericAgentRegistry::open_user(identity,tenant,session).await?;
        Ok(Self{registry,actor})
    }
    pub async fn register(&self,name:&str,provider:Option<&str>,session_ref:Option<&str>,expires:i64,capabilities:&[String])->Result<(String,Zeroizing<String>),HumanBusinessError>{
        Ok(self.registry.register(&self.actor,name,provider,session_ref,expires,capabilities).await?)
    }
    pub async fn revoke(&self,agent:&str)->Result<(),HumanBusinessError>{Ok(self.registry.revoke(&self.actor,agent).await?)}
    pub async fn change_channel_member(&self,channel:&str,agent:&str,role:&str,enabled:bool,key:&str)->Result<(),HumanBusinessError>{
        Ok(self.registry.change_channel_member(&self.actor,channel,agent,role,enabled,key).await?)
    }
}
impl GenericAgentSession {
    pub async fn authenticate(identity:&PgIdentityStore,tenant:&TenantId,token:&str,capability:&str)->Result<Self,HumanBusinessError>{
        let (registry,proof)=GenericAgentRegistry::open_agent(identity,tenant,token,capability).await?;
        Ok(Self{registry,proof})
    }
    pub async fn channels(&self)->Result<Vec<(String,String)>,HumanBusinessError>{Ok(self.registry.channels(&self.proof).await?)}
    pub async fn threads(&self,channel:&str)->Result<Vec<(String,String,String)>,HumanBusinessError>{Ok(self.registry.threads(&self.proof,channel).await?)}
    pub async fn messages(&self,channel:&str,thread:&str)->Result<Vec<(String,String,String,String)>,HumanBusinessError>{Ok(self.registry.messages(&self.proof,channel,thread).await?)}
    pub async fn send(&self,channel:&str,thread:Option<&str>,body:&str,key:&str)->Result<String,HumanBusinessError>{Ok(self.registry.send(&self.proof,channel,thread,body,key).await?)}
    pub async fn create_task(&self,channel:&str,thread:&str,key:&str,objective:&str,policy:&str)->Result<crate::collaboration::Task,HumanBusinessError>{
        Ok(super::host_seam::to_task(self.registry.create_task(&self.proof,channel,thread,key,objective,policy).await?))
    }
}
