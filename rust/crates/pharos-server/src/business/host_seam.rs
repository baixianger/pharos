//! Candidate human-only transaction seam; it is not mounted by Host.
//! The transport must authenticate the principal and obtain the current membership
//! instance; the database independently rechecks both inside each transaction.
use super::store::{Actor, CheckedTenant, Error};
use crate::{TenantId, identity::PgIdentityStore};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HumanBusinessError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
    UnknownCommit,
    MissingCapability,
}
impl fmt::Display for HumanBusinessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid request",
            Self::Denied => "access denied",
            Self::Conflict => "request conflict",
            Self::Unavailable => "business unavailable",
            Self::UnknownCommit => "business commit outcome unknown",
            Self::MissingCapability => "business capability unavailable",
        })
    }
}
impl std::error::Error for HumanBusinessError {}
impl From<Error> for HumanBusinessError {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid => Self::Invalid,
            Error::Denied => Self::Denied,
            Error::Conflict => Self::Conflict,
            Error::Unavailable => Self::Unavailable,
            Error::UnknownCommit => Self::UnknownCommit,
            Error::MissingCapability => Self::MissingCapability,
        }
    }
}

/// An identity-bound tenant capability. It exposes neither a pool nor SQL.
/// Opening is not proof of an authenticated HTTP session and does not provision
/// the tenant; transport authentication remains mandatory.
pub(crate) struct HumanBusiness {
    identity: PgIdentityStore,
    tenant: CheckedTenant,
    actor: Actor,
}
impl HumanBusiness {
    pub(crate) async fn message_author_names(&self,ids:&[String])->Result<std::collections::HashMap<String,String>,HumanBusinessError>{
        Ok(self.tenant.message_author_names(&self.actor,ids).await?)
    }
    #[cfg(test)]
    pub(crate) async fn open(
        identity: &PgIdentityStore,
        tenant: &TenantId,
        principal: &str,
        membership: &str,
    ) -> Result<Self, HumanBusinessError> {
        if membership.is_empty()
            || membership.len() > 256
            || membership.chars().any(char::is_control)
        {
            return Err(HumanBusinessError::Invalid);
        }
        let tenant = CheckedTenant::open(identity, tenant, principal).await?;
        Ok(Self {
            identity: identity.clone(),
            tenant,
            actor: Actor {
                principal: principal.into(),
                membership: membership.into(),
            },
        })
    }
    pub(crate) async fn open_session(identity:&PgIdentityStore,tenant:&TenantId,principal:&str,membership:&str,session_id:&str)->Result<Self,HumanBusinessError> {
        if membership.is_empty() || membership.len()>256 || membership.chars().any(char::is_control) || session_id.is_empty() || session_id.len()>256 || session_id.chars().any(char::is_control) {return Err(HumanBusinessError::Invalid)}
        let mut tenant=CheckedTenant::open(identity,tenant,principal).await?;
        tenant.require_session(session_id);
        Ok(Self {identity:identity.clone(),tenant,actor:Actor{principal:principal.into(),membership:membership.into()}})
    }
    pub(crate) async fn create_task(&self,thread:&str,key:&str,objective:&str,policy:&str)->Result<crate::collaboration::Task,HumanBusinessError> {
        let task=to_task(self.tenant.create_task(&self.actor,thread,key,objective,policy).await?); self.enrich_task(task).await
    }
    pub(crate) async fn task(&self,thread:&str)->Result<crate::collaboration::Task,HumanBusinessError> {
        let task=to_task(self.tenant.task(&self.actor,thread).await?); self.enrich_task(task).await
    }
    pub(crate) async fn tasks(&self,channel:&str)->Result<Vec<crate::collaboration::Task>,HumanBusinessError> {
        let mut tasks=Vec::new(); for row in self.tenant.tasks(&self.actor,channel).await? { tasks.push(self.enrich_task(to_task(row)).await?); } Ok(tasks)
    }
    pub(crate) async fn tasks_page(&self,channel:&str,state:Option<&str>,before:Option<&str>,limit:u32)->Result<Vec<crate::collaboration::Task>,HumanBusinessError> {
        let mut tasks=Vec::new(); for row in self.tenant.tasks_page(&self.actor,channel,state,before,limit).await? { tasks.push(self.enrich_task(to_task(row)).await?); } Ok(tasks)
    }
    async fn enrich_task(&self,mut task:crate::collaboration::Task)->Result<crate::collaboration::Task,HumanBusinessError> {
        let (author,attempts,reviews)=self.tenant.task_details(&self.actor,&task.channel_id,&task.thread_id).await?;
        task.author=author; task.attempts=attempts; task.reviews=reviews; Ok(task)
    }
    // Internal candidate only. Transport must bind a framework session and
    // validate explicit owner session sharing before invoking worker_grant.
    pub(crate) async fn worker_grant(&self,key:&str,ch:&str,node:&str,session:&str,project:Option<&str>,expires:i64)->Result<String,HumanBusinessError>{
        Ok(self.tenant.worker_grant(&self.actor,key,ch,node,session,project,expires).await?)
    }
    pub(crate) async fn worker_dispatch(&self,key:&str,ch:&str,thread:&str,node:&str,grant:&str,revision:i64)->Result<String,HumanBusinessError>{
        Ok(self.tenant.worker_dispatch(&self.actor,key,ch,thread,node,grant,revision).await?)
    }
    pub(crate) async fn worker_review(&self,ch:&str,thread:&str,revision:i64,digest:&str,approved:bool)->Result<(),HumanBusinessError>{
        Ok(self.tenant.worker_review(&self.actor,ch,thread,revision,digest,approved).await?)
    }
    pub(crate) async fn recover_expired_worker(&self,ch:&str,operation:&str,epoch:i64,revision:i64)->Result<(),HumanBusinessError>{
        Ok(self.tenant.recover_expired_worker(&self.actor,ch,operation,epoch,revision).await?)
    }
    /// Current authorized channels in creation order.
    pub async fn list_channels(&self)->Result<Vec<HumanChannel>,HumanBusinessError> {
        Ok(self.tenant.list_channels(&self.actor).await?.into_iter().map(|(id,name)|HumanChannel{id,name}).collect())
    }
    /// Active channel members whose membership instance is still current.
    pub async fn list_channel_members(&self,channel:&str)->Result<Vec<HumanChannelMember>,HumanBusinessError> {
        Ok(self.tenant.list_channel_members(&self.actor,channel).await?.into_iter().map(|(principal_id,membership_id,role,display_name,kind,actor_id)|HumanChannelMember{principal_id,membership_id,role,display_name,kind,actor_id}).collect())
    }
    pub async fn list_threads(&self,channel:&str)->Result<Vec<HumanThread>,HumanBusinessError> {
        Ok(self.tenant.list_threads(&self.actor,channel).await?.into_iter().map(|(id,channel_id,title,root_message_id)|HumanThread{id,channel_id,title,root_message_id}).collect())
    }
    pub async fn list_thread_messages(&self,thread:&str)->Result<Vec<HumanMessage>,HumanBusinessError> {
        Ok(self.tenant.list_thread_messages(&self.actor,thread).await?.into_iter().map(|x|HumanMessage{id:x.id,channel_id:x.channel,thread_id:thread.to_owned(),body:x.body,author_principal_id:x.owner,author_kind:x.kind,author_actor_id:x.actor,author_session_ref:x.session,reply_to_message_id:x.reply,created_at_ms:Some(x.created_at_ms)}).collect())
    }
    pub async fn thread_page(&self,thread:&str,before:Option<&str>,after:Option<&str>,limit:u32)->Result<Vec<HumanMessage>,HumanBusinessError> {
        Ok(self.tenant.thread_page(&self.actor,thread,before,after,limit).await?.into_iter().map(|x|HumanMessage{id:x.id,channel_id:x.channel,thread_id:thread.to_owned(),body:x.body,author_principal_id:x.owner,author_kind:x.kind,author_actor_id:x.actor,author_session_ref:x.session,reply_to_message_id:x.reply,created_at_ms:Some(x.created_at_ms)}).collect())
    }
    /// Return the committed channel identifier. UnknownCommit must be resolved
    /// by replaying the identical request key and body; never manufacture success.
    pub async fn create_channel(
        &self,
        name: &str,
        request_key: &str,
    ) -> Result<HumanChannel, HumanBusinessError> {
        let id = self
            .tenant
            .create_channel(&self.actor, name, request_key)
            .await?;
        Ok(HumanChannel {
            id,
            name: name.trim().to_owned(),
        })
    }
    pub async fn create_thread(
        &self,
        channel: &str,
        title: &str,
        request_key: &str,
    ) -> Result<HumanThread, HumanBusinessError> {
        let id = self
            .tenant
            .create_thread(&self.actor, channel, title, request_key)
            .await?;
        Ok(HumanThread {
            id,
            channel_id: channel.to_owned(),
            title: title.trim().to_owned(),
            root_message_id: None,
        })
    }
    pub async fn create_rooted_thread(&self,channel:&str,title:&str,key:&str,root:&str)->Result<HumanThread,HumanBusinessError>{
        let id=self.tenant.create_rooted_thread(&self.actor,channel,title,key,root).await?;
        Ok(HumanThread{id,channel_id:channel.to_owned(),title:title.trim().to_owned(),root_message_id:Some(root.to_owned())})
    }
    /// The existing HTTP route addresses a thread, so resolution and
    /// authorization occur within the message transaction.
    pub async fn send_thread(
        &self,
        thread: &str,
        body: &str,
        request_key: &str,
    ) -> Result<HumanMessage, HumanBusinessError> {
        let x = self.tenant.send_thread(&self.actor, thread, body, request_key).await?;
        Ok(HumanMessage {id:x.id,channel_id:x.channel,thread_id:thread.to_owned(),body:x.body,author_principal_id:x.owner,author_kind:x.kind,author_actor_id:x.actor,author_session_ref:x.session,reply_to_message_id:x.reply,created_at_ms:Some(x.created_at_ms)})
    }
    pub async fn send_thread_reply(&self, thread:&str, body:&str, request_key:&str, reply:Option<&str>) -> Result<HumanMessage, HumanBusinessError> {
        let x=self.tenant.send_thread_reply(&self.actor,thread,body,request_key,reply).await?;
        Ok(HumanMessage{id:x.id,channel_id:x.channel,thread_id:thread.to_owned(),body:x.body,author_principal_id:x.owner,author_kind:x.kind,author_actor_id:x.actor,author_session_ref:x.session,reply_to_message_id:x.reply,created_at_ms:Some(x.created_at_ms)})
    }

}

pub(super) fn to_task(row:super::store::TaskRow)->crate::collaboration::Task {
    crate::collaboration::Task {thread_id:row.thread_id,channel_id:row.channel_id,objective:row.objective,state:row.state,revision:row.revision,result:row.result,review_policy:row.review_policy,cancel_status:None,author:None,created_at:None,updated_at:None,attempts:vec![],reviews:vec![]}
}

/// Fields required by the current human message HTTP response. Wire adapters
/// derive the fixed human/local author tags after authenticating the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanMessage {
    pub id: String,
    pub channel_id: String,
    pub thread_id: String,
    pub body: String,
    pub author_principal_id: String,
    pub author_kind:String, pub author_actor_id:String, pub author_session_ref:Option<String>, pub reply_to_message_id:Option<String>, pub created_at_ms:Option<i64>,
}

/// Exact fields in the existing create-channel response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanChannel {
    pub id: String,
    pub name: String,
}
/// Exact fields in the channel-member projection; display name is optional.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanChannelMember {
    pub principal_id: String,
    pub membership_id: String,
    pub role: String,
    pub display_name: Option<String>,
    pub kind: String,
    pub actor_id: String,
}
/// Exact fields in the existing create-thread response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanThread {
    pub id: String,
    pub channel_id: String,
    pub title: String,
    pub root_message_id: Option<String>,
}

impl HumanBusiness {
    pub(crate) async fn channel_page(&self,ch:&str,before:Option<&str>,after:Option<&str>,limit:u32)->Result<Option<Vec<super::store::channel_stream_domain::ChannelMessage>>,HumanBusinessError>{
        Ok(self.tenant.channel_page_checked(&self.actor,ch,before,after,limit).await?)
    }
    pub(crate) async fn channel_send(&self,ch:&str,body:&str,key:&str,reply:Option<&str>)->Result<super::store::channel_stream_domain::ChannelMessage,HumanBusinessError>{
        self.channel_send_with_origin(ch,body,key,reply,None).await
    }
    pub(crate) async fn channel_send_with_origin(&self,ch:&str,body:&str,key:&str,reply:Option<&str>,origin:Option<&super::ClientOrigin>)->Result<super::store::channel_stream_domain::ChannelMessage,HumanBusinessError>{
        Ok(self.tenant.channel_send_checked(&self.actor,ch,body,key,reply,origin).await?)
    }
    pub(crate) async fn channel_request(&self,ch:&str,key:&str)->Result<Option<super::store::channel_stream_domain::ChannelMessage>,HumanBusinessError>{
        Ok(self.tenant.channel_request_checked(&self.actor,ch,key).await?)
    }
}

// Temporary release fence: replace only with an independently measured exact
// generic-human catalog/ACL/manifest validator. Never treat a flag as proof.
fn generic_human_catalog_measured() -> Result<(),HumanBusinessError> { if crate::business::measured_pg::generic_human() { Ok(()) } else { Err(HumanBusinessError::MissingCapability) } }
impl HumanBusiness {
    pub(crate) async fn generic_human_create(&self,ch:&str,thread:&str,key:&str,spec:&crate::human_requests::Spec)->Result<crate::human_requests::Request,HumanBusinessError>{
        generic_human_catalog_measured()?;let id=crate::control::initializer::checked_identity(&self.identity).await.map_err(|_|HumanBusinessError::Unavailable)?;Ok(self.tenant.generic_human_create(&self.actor,&id,ch,thread,key,spec).await?)
    }
    pub(crate) async fn generic_human_list(&self,ch:&str,thread:Option<&str>)->Result<Vec<crate::human_requests::Request>,HumanBusinessError>{
        generic_human_catalog_measured()?;let id=crate::control::initializer::checked_identity(&self.identity).await.map_err(|_|HumanBusinessError::Unavailable)?;Ok(self.tenant.generic_human_list(&self.actor,&id,ch,thread).await?)
    }
    pub(crate) async fn generic_human_decide(&self,ch:&str,id:&str,revision:i64,key:&str,answer:&crate::human_requests::Answer)->Result<Option<crate::human_requests::Decision>,HumanBusinessError>{
        generic_human_catalog_measured()?;let binding=crate::control::initializer::checked_identity(&self.identity).await.map_err(|_|HumanBusinessError::Unavailable)?;Ok(self.tenant.generic_human_decide(&self.actor,&binding,ch,id,revision,key,answer).await?)
    }
}

#[cfg(feature = "superagent")]
impl HumanBusiness {
    pub(crate) async fn superagent_direct_send_with_origin(&self,channel:&str,key:&str,body:&str,actions:&[String],threads:&[String],origin:Option<&super::ClientOrigin>)->Result<super::DirectChatReceipt,HumanBusinessError>{
        let (run_id,message_id)=self.tenant.superagent_direct_send(&self.actor,channel,key,body,actions,threads,origin).await?;
        Ok(super::DirectChatReceipt { message_id, run_id })
    }
    pub(crate) async fn superagent_direct_send(&self,channel:&str,key:&str,body:&str,actions:&[String],threads:&[String])->Result<super::DirectChatReceipt,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        let (run_id,message_id)=self.tenant.superagent_direct_send(&self.actor,channel,key,body,actions,threads,None).await?;
        Ok(super::DirectChatReceipt{message_id,run_id})
    }
    pub(crate) async fn superagent_list(&self)->Result<Vec<super::SuperAgentBinding>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_list(&self.actor).await?)
    }
    pub(crate) async fn superagent_single(&self,channel:&str)->Result<Option<super::SuperAgentBinding>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_single(&self.actor,channel).await?)
    }
    pub(crate) async fn superagent_direct_messages(&self,channel:&str,latest:bool,position:Option<i64>,limit:u32)->Result<super::DirectChatPage,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_direct_messages(&self.actor,channel,latest,position,limit).await?)
    }
    pub(crate) async fn superagent_direct_request(&self,channel:&str,request:&str)->Result<Option<super::SuperAgentRunView>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_direct_request(&self.actor,channel,request).await?)
    }
    pub(crate) async fn superagent_run_status(&self,channel:&str,run:&str)->Result<Option<super::SuperAgentRunView>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_run_status(&self.actor,channel,run).await?)
    }
}

impl HumanBusiness {
    /// Revalidate the measured Super Agent namespace before touching its v4
    /// tables. A missing or drifted catalog refuses the capability instead of
    /// reading a lookalike table.
    async fn superagent_surface_gate(&self)->Result<(),HumanBusinessError>{
        if !super::measured_pg::superagent(){return Err(HumanBusinessError::MissingCapability)}
        let id=crate::control::initializer::checked_identity(&self.identity).await.map_err(|_|HumanBusinessError::Unavailable)?;
        let db=self.identity.database();
        super::superagent_catalog::validate(&db,&id.1,&id.2).await.map_err(|_|HumanBusinessError::MissingCapability)?;
        super::superagent_catalog::validate_manifest(&db,&id.1,&id.2,&id.0,&id.3).await.map_err(|_|HumanBusinessError::MissingCapability)?;
        Ok(())
    }
    pub(crate) async fn is_tenant_admin(&self)->Result<bool,HumanBusinessError>{
        Ok(self.tenant.actor_is_tenant_admin(&self.actor).await?)
    }
    pub(crate) async fn issue_worker_grant(&self,channel:&str,grant:&str,node:&str,session:&str,project:Option<&str>,expires_ms:i64,revision:i64)->Result<bool,HumanBusinessError>{
        Ok(self.tenant.issue_worker_grant(&self.actor,channel,grant,node,session,project,expires_ms,revision).await?)
    }
    pub(crate) async fn superagent_settings_get(&self)->Result<Option<u8>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_setting_get(&self.actor).await?)
    }
    pub(crate) async fn superagent_settings_set(&self,percent:Option<u8>)->Result<Option<u8>,HumanBusinessError>{
        self.superagent_surface_gate().await?;
        Ok(self.tenant.superagent_setting_set(&self.actor,percent).await?)
    }
}

impl HumanBusiness {
    pub(crate) async fn resolve_membership(&self, principal:&str)->Result<String,HumanBusinessError> {
        Ok(self.tenant.resolve_human_membership(principal).await?)
    }
    pub(crate) async fn change_human_member(&self, channel:&str, target_membership:&str, role:&str, enabled:bool, key:&str)->Result<(),HumanBusinessError> {
        self.tenant.change_human_channel_member(&self.actor,channel,target_membership,role,enabled,key).await?;Ok(())
    }
}

// The `pharos_human` sources are measured; each operation still validates the
// live catalog and manifest on the checked pool before trusting a row.
#[cfg(feature="superagent")]
fn coordinator_human_catalog_measured()->Result<(),HumanBusinessError>{
    if super::measured_pg::human(){Ok(())}else{Err(HumanBusinessError::MissingCapability)}
}
#[cfg(feature="superagent")]
impl HumanBusiness {
    async fn coordinator_human_binding(&self)->Result<(String,String,String,String),HumanBusinessError>{
        coordinator_human_catalog_measured()?;
        crate::control::initializer::checked_identity(&self.identity).await.map_err(|_|HumanBusinessError::Unavailable)
    }
    pub(crate) async fn coordinator_human_list(&self,ch:&str)->Result<Vec<crate::human_requests::Request>,HumanBusinessError>{
        let binding=self.coordinator_human_binding().await?;
        Ok(self.tenant.human_list(&self.actor,&binding,ch).await?)
    }
    pub(crate) async fn coordinator_human_view(&self,ch:&str,id:&str,revision:i64,hash:&str)->Result<(),HumanBusinessError>{
        let binding=self.coordinator_human_binding().await?;
        Ok(self.tenant.human_view(&self.actor,&binding,ch,id,revision,hash).await?)
    }
    pub(crate) async fn coordinator_human_decide(&self,ch:&str,id:&str,revision:i64,hash:&str,key:&str,answer:&crate::human_requests::Answer)->Result<String,HumanBusinessError>{
        let binding=self.coordinator_human_binding().await?;
        Ok(self.tenant.human_decide(&self.actor,&binding,ch,id,revision,hash,key,answer).await?)
    }
}
