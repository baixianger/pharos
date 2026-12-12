//! Closed checked collaboration capability. No database handles escape.
use super::{HumanBusiness,HumanBusinessError};
use crate::{TenantId,TenantRuntime,collaboration::{ChatActor,ChatActorKind,HostedAuthorOrigin,CollaborationStore},identity::{PgIdentityStore,LocalSessionAuthority,AuthenticatedSession,PgAuthenticatedSession},maintenance::HostLease};
use std::{sync::Arc,time::Duration};
use tokio::sync::Semaphore;
use crate::tenant_access::MembershipAuthority;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum BusinessError { Invalid,Denied,NotFound,Conflict,Unavailable,UnknownCommit,MissingCapability }
impl From<crate::Error> for BusinessError {fn from(e:crate::Error)->Self {match e {crate::Error::InvalidTenantId|crate::Error::InvalidPath=>Self::Invalid,crate::Error::NotFound=>Self::NotFound,crate::Error::Conflict=>Self::Conflict,_=>Self::Unavailable}}}
impl From<HumanBusinessError> for BusinessError {fn from(e:HumanBusinessError)->Self {match e {HumanBusinessError::Invalid=>Self::Invalid,HumanBusinessError::Denied=>Self::Denied,HumanBusinessError::Conflict=>Self::Conflict,HumanBusinessError::Unavailable=>Self::Unavailable,HumanBusinessError::UnknownCommit=>Self::UnknownCommit,HumanBusinessError::MissingCapability=>Self::MissingCapability}}}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct BusinessChannel {pub id:String,pub name:String}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct BusinessThread {pub id:String,pub channel_id:String,pub title:String,pub root_message_id:Option<String>}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct BusinessAuthor {pub kind:String,pub actor_id:String,pub owner_principal_id:String,pub session_ref:Option<String>,pub origin:String,pub home_tenant_id:Option<String>}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct BusinessMessage {pub id:String,pub thread_id:String,pub author:BusinessAuthor,pub body:String,pub reply_to_message_id:Option<String>,pub created_at_ms:Option<i64>}
#[derive(Clone)] enum Backend { Local{lease:Arc<HostLease>,gate:Arc<Semaphore>,authority:LocalSessionAuthority}, Postgres(PgIdentityStore) }
#[derive(Clone)] pub struct BusinessLedger {backend:Backend}
enum Scoped {Local{lease:Arc<HostLease>,gate:Arc<Semaphore>,runtime:Arc<TenantRuntime>,actor:ChatActor,proof:LocalProof,authority:LocalSessionAuthority},Postgres{business:HumanBusiness,actor:ChatActor}}
enum LocalProof { Human(AuthenticatedSession), Agent(crate::agents::AgentProof) }
impl Clone for LocalProof {fn clone(&self)->Self {match self {Self::Human(p)=>Self::Human(p.clone()),Self::Agent(p)=>Self::Agent(p.clone())}}}
pub struct BusinessScope {inner:Scoped}
impl BusinessLedger {
    /// Session-bound PG provision; a reservation alone never becomes ready.
    pub async fn provision_postgres(&self,proof:&PgAuthenticatedSession,org:&str,key:&str)->Result<TenantId,BusinessError> {
        match &self.backend {
            Backend::Postgres(identity)=>super::tenant_provision::provision(identity,proof,org,key).await.map_err(|e|match e {super::store::Error::Invalid=>BusinessError::Invalid,super::store::Error::Denied=>BusinessError::Denied,super::store::Error::Conflict=>BusinessError::Conflict,super::store::Error::UnknownCommit=>BusinessError::UnknownCommit,super::store::Error::MissingCapability=>BusinessError::MissingCapability,_=>BusinessError::Unavailable}),
            _=>Err(BusinessError::Unavailable),
        }
    }

    /// The existing Host's lease is retained by every blocking operation.
    pub fn open_local(lease:Arc<HostLease>,authority:LocalSessionAuthority)->Self {Self{backend:Backend::Local{lease,gate:Arc::new(Semaphore::new(16)),authority}}}
    /// Rechecks identity, role, control mapping catalog and the v2 business catalog.
    pub async fn open_postgres(checked:&PgIdentityStore)->Result<Self,BusinessError> {
        super::store::validate_namespace(checked).await.map_err(|_|BusinessError::Unavailable)?;
        Ok(Self{backend:Backend::Postgres(checked.clone())})
    }
    /// The caller resolves actor from a live authenticated session or registered
    /// local agent; this method is not a session authenticator.
    pub fn bind_local(&self,runtime:TenantRuntime,actor:ChatActor,proof:AuthenticatedSession)->Result<BusinessScope,BusinessError> {
        match &self.backend {
            Backend::Local{lease,gate,authority} if lease.valid_for(&runtime) && runtime.root.parent().is_some_and(|root| authority.store().matches_effect_root(root)) && actor.kind==ChatActorKind::User && actor.actor_id==proof.principal() && actor.owner_principal_id==proof.principal() && actor.session_ref.is_none() => Ok(BusinessScope{inner:Scoped::Local{lease:lease.clone(),gate:gate.clone(),runtime:Arc::new(runtime),actor,proof:LocalProof::Human(proof),authority:authority.clone()}}),
            _=>Err(BusinessError::Unavailable)
        }
    }
    /// Agent actor fields come exclusively from the opaque registry proof.
    pub fn bind_local_agent(&self,runtime:TenantRuntime,proof:crate::agents::AgentProof)->Result<BusinessScope,BusinessError> {
        match &self.backend {
            Backend::Local{lease,gate,authority} if lease.valid_for(&runtime) && runtime.root.parent().is_some_and(|root|authority.store().matches_effect_root(root)) => {
                let actor=proof.actor();
                Ok(BusinessScope{inner:Scoped::Local{lease:lease.clone(),gate:gate.clone(),runtime:Arc::new(runtime),actor,proof:LocalProof::Agent(proof),authority:authority.clone()}})
            }
            _=>Err(BusinessError::Unavailable)
        }
    }
    /// PG currently supports only session-resolved human actors. Each operation
    /// rechecks membership and tenant/channel authority inside its transaction.
    /// Bind only a framework-issued, same-pool proof; an arbitrary actor cannot
    /// be supplied as authority.
    /// ```compile_fail
    /// # async fn invalid(ledger:&pharos_server::business::BusinessLedger, tenant:&pharos_server::TenantId, actor:pharos_server::collaboration::ChatActor) {
    /// let _ = ledger.bind_postgres(tenant, actor).await;
    /// # }
    /// ```
    pub async fn bind_postgres(&self,tenant:&TenantId,proof:PgAuthenticatedSession)->Result<BusinessScope,BusinessError> {
        let Backend::Postgres(identity)=&self.backend else{return Err(BusinessError::Unavailable)};
        if !proof.matches(identity) {return Err(BusinessError::Denied)}
        let principal=proof.principal().to_owned();
        let control=crate::control::PgControlStore::open(identity).await.map_err(|_|BusinessError::Unavailable)?;
        let mapping=control.lookup_reserved_tenant(&principal,tenant).await.map_err(|e|match e {crate::control::ControlError::Denied=>BusinessError::Denied,_=>BusinessError::Unavailable})?;
        let membership=crate::identity::IdentityMembership::new(&identity.clone().into()).membership_id(&principal,&mapping.organization_id).await.map_err(|_|BusinessError::Unavailable)?.ok_or(BusinessError::Denied)?;
        let business=HumanBusiness::open_session(identity,tenant,&principal,&membership,proof.session_id()).await?;
        let actor=ChatActor {kind:ChatActorKind::User,actor_id:principal.clone(),owner_principal_id:principal,membership_instance:membership,session_ref:None};
        Ok(BusinessScope{inner:Scoped::Postgres{business,actor}})
    }
    /// Worker/task support has not been implemented for both backends.
    pub fn require_worker_tasks(&self)->Result<(),BusinessError>{Err(BusinessError::MissingCapability)}
}
// Fixed, opt-in debug-build diagnostics; no errors, paths or values are logged.
fn local_gate_diagnostic(stage:&'static str, class:&'static str) {
    #[cfg(debug_assertions)]
    if std::env::var_os("PHAROS_TEST_LOCAL_GATE_DIAGNOSTICS").is_some() { eprintln!("local_gate stage={stage} class={class}"); }
    #[cfg(not(debug_assertions))]
    let _=(stage,class);
}
fn local_sqlite_class(error:&rusqlite::Error)->&'static str {
    match error.sqlite_error_code() {Some(rusqlite::ErrorCode::DatabaseBusy)=>"busy",Some(rusqlite::ErrorCode::DatabaseLocked)=>"locked",_=>"other"}
}
fn local_error_class(error:&crate::Error)->&'static str {
    match error {crate::Error::Sql(e)=>local_sqlite_class(e),crate::Error::InvalidPath=>"invalid",crate::Error::InsecurePermissions=>"permissions",crate::Error::NotFound=>"not_found",_=>"other"}
}
impl BusinessScope {
    /// Resolve only authors of messages visible to this checked scope.
    pub async fn message_author_names(&self,ids:&[String])->Result<std::collections::HashMap<String,String>,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.message_author_names(ids).await?),_=>Ok(Default::default())}
    }
    fn authorize_capability(&self,required:Option<&str>)->Result<(),BusinessError> {
        if let Scoped::Local{proof:LocalProof::Agent(p),..}=&self.inner {
            if required!=Some(p.capability()) {return Err(BusinessError::Denied);}
        }
        Ok(())
    }
    async fn local<T,F>(&self,write:bool,work:F)->Result<T,BusinessError> where T:Send+'static,F:FnOnce(&CollaborationStore,&ChatActor)->crate::Result<T>+Send+'static {
        self.local_deadline(write,Duration::from_secs(30),work).await
    }
    async fn local_deadline<T,F>(&self,write:bool,deadline:Duration,work:F)->Result<T,BusinessError> where T:Send+'static,F:FnOnce(&CollaborationStore,&ChatActor)->crate::Result<T>+Send+'static {
        let Scoped::Local{lease,gate,runtime,actor,proof,authority}=&self.inner else{return Err(BusinessError::Unavailable)};
        let permit=gate.clone().try_acquire_owned().map_err(|_|BusinessError::Unavailable)?;
        let lease=lease.clone();let runtime=runtime.clone();let actor=actor.clone();let proof=proof.clone();let authority=authority.clone();
        let mut task=tokio::task::spawn_blocking(move|| {
            let _permit=permit;
            if !lease.valid_for(&runtime) {local_gate_diagnostic("lease","invalid");return Err(BusinessError::Unavailable)}
            let mapping=crate::tenant_access::business_mapping_gate(&runtime).map_err(|_|{local_gate_diagnostic("mapping","unavailable");BusinessError::Unavailable})?;
            let _identity=match &proof {
                LocalProof::Human(p)=>authority.store().begin_effect_gate(p,&mapping.organization,&actor.membership_instance),
                LocalProof::Agent(p)=>authority.store().begin_agent_owner_gate(p,&mapping.organization),
            }.map_err(|e|{
                if e.is::<crate::identity::IdentityGateDenied>() {local_gate_diagnostic("identity","denied");BusinessError::Denied}
                else {let class=e.downcast_ref::<rusqlite::Error>().map(local_sqlite_class).unwrap_or("other");local_gate_diagnostic("identity",class);BusinessError::Unavailable}
            })?;
            let (_tenant_guard,_agent_guard)=match &proof {
                LocalProof::Agent(p)=>(None,Some(crate::agents::Registry::begin_effect_gate(&runtime,p,mapping.token()).map_err(|e|{local_gate_diagnostic("agent",local_error_class(&e));BusinessError::from(e)})?)),
                LocalProof::Human(_)=>(Some(crate::tenant_access::business_tenant_gate(&runtime,mapping.token()).map_err(|e|{local_gate_diagnostic("tenant",local_error_class(&e));BusinessError::Unavailable})?),None),
            };
            let store=runtime.collaboration().map_err(|e|{local_gate_diagnostic("chat_open",local_error_class(&e));BusinessError::from(e)})?;
            work(&store,&actor).map_err(|e|{local_gate_diagnostic("chat_effect",local_error_class(&e));BusinessError::from(e)})
        });
        match tokio::time::timeout(deadline,&mut task).await {Ok(Ok(result))=>result,Ok(Err(_))=>Err(if write{BusinessError::UnknownCommit}else{BusinessError::Unavailable}),Err(_)=>Err(if write{BusinessError::UnknownCommit}else{BusinessError::Unavailable})}
    }
    /// Existing Thread-owned task contract; PG Agent scope remains unsupported.
    pub async fn create_task(&self,key:&str,thread:&str,objective:&str,policy:&str)->Result<crate::collaboration::Task,BusinessError>{
        self.authorize_capability(Some("task.create"))?;
        match &self.inner {
            Scoped::Local{..}=>{let(k,t,o,p)=(key.to_owned(),thread.to_owned(),objective.to_owned(),policy.to_owned());self.local(true,move|s,a|{let channel=s.thread_channel(&t)?;s.create_task(a,&k,&channel,&t,&o,&p)}).await},
            Scoped::Postgres{business,..}=>Ok(business.create_task(thread,key,objective,policy).await?),
        }
    }
    pub async fn task(&self,thread:&str)->Result<crate::collaboration::Task,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {
            Scoped::Local{..}=>{let t=thread.to_owned();self.local(true,move|s,a|{let channel=s.thread_channel(&t)?;s.task(a,&channel,&t)}).await},
            Scoped::Postgres{business,..}=>Ok(business.task(thread).await?),
        }
    }
    pub async fn tasks(&self,channel:&str)->Result<Vec<crate::collaboration::Task>,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {
            Scoped::Local{..}=>{let channel=channel.to_owned();self.local(true,move|s,a|s.tasks(a,&channel)).await},
            Scoped::Postgres{business,..}=>Ok(business.tasks(channel).await?),
        }
    }
    pub async fn tasks_page(&self, channel:&str, state:Option<&str>, before:Option<&str>, limit:u32)->Result<Vec<crate::collaboration::Task>,BusinessError> {
        self.authorize_capability(Some("channel.read"))?;
        if !(1..=100).contains(&limit) || state.is_some_and(|s| !matches!(s,"ready"|"queued"|"running"|"awaiting_review"|"uncertain"|"cancel_requested"|"completed"|"failed"|"cancelled")) { return Err(BusinessError::Invalid); }
        match &self.inner {
            Scoped::Local{..} => { let channel=channel.to_owned(); let state=state.map(str::to_owned); let before=before.map(str::to_owned); self.local(true,move|s,a|s.tasks_page(a,&channel,state.as_deref(),before.as_deref(),limit)).await },
            Scoped::Postgres{business,..} => Ok(business.tasks_page(channel,state,before,limit).await?),
        }
    }
    pub async fn channels(&self)->Result<Vec<BusinessChannel>,BusinessError> {self.authorize_capability(Some("channel.read"))?;match &self.inner {Scoped::Local{..}=>self.local(false,|s,a|Ok(s.channels(a)?.into_iter().map(|x|BusinessChannel{id:x.channel_id,name:x.title}).collect())).await,Scoped::Postgres{business,..}=>Ok(business.list_channels().await?.into_iter().map(|x|BusinessChannel{id:x.id,name:x.name}).collect())}}
    pub async fn threads(&self,channel:&str)->Result<Vec<BusinessThread>,BusinessError> {self.authorize_capability(Some("channel.read"))?;match &self.inner {Scoped::Local{..}=>{let c=channel.to_owned();self.local(false,move|s,a|Ok(s.threads(a,&c)?.into_iter().map(|x|BusinessThread{id:x.thread_id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id}).collect())).await},Scoped::Postgres{business,..}=>Ok(business.list_threads(channel).await?.into_iter().map(|x|BusinessThread{id:x.id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id}).collect())}}
    pub async fn thread_page(&self, thread:&str, before:Option<&str>, after:Option<&str>, limit:u32) -> Result<Vec<BusinessMessage>,BusinessError> {
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {
            Scoped::Local{..} => {
                let thread=thread.to_owned(); let before=before.map(str::to_owned); let after=after.map(str::to_owned);
                self.local(false,move|s,a| {
                    let channel=s.thread_channel(&thread)?;
                    Ok(s.thread_page(a,&channel,&thread,before.as_deref(),after.as_deref(),limit)?.into_iter().map(|x| {
                        let (origin,home)=match x.author.origin {HostedAuthorOrigin::Local=>("local".to_owned(),None),HostedAuthorOrigin::Guest{home_tenant_id}=>("guest".to_owned(),Some(home_tenant_id))};
                        BusinessMessage{id:x.message.id,thread_id:thread.clone(),author:BusinessAuthor{kind:kind(x.author.kind),actor_id:x.author.actor_id,owner_principal_id:x.author.owner_principal_id,session_ref:x.author.session_ref,origin,home_tenant_id:home},reply_to_message_id:x.message.reply_to.as_ref().map(|r|r.message_id.clone()),created_at_ms:chrono::DateTime::parse_from_rfc3339(&x.message.timestamp).ok().map(|t|t.timestamp_millis()),body:x.message.text}
                    }).collect())
                }).await
            }
            Scoped::Postgres{business,..} => Ok(business.thread_page(thread,before,after,limit).await?.into_iter().map(|x| BusinessMessage{id:x.id,thread_id:x.thread_id,author:BusinessAuthor{kind:if x.author_kind=="agent" {"agent"} else {"user"}.into(),actor_id:x.author_actor_id,owner_principal_id:x.author_principal_id,session_ref:x.author_session_ref,origin:"local".into(),home_tenant_id:None},body:x.body,reply_to_message_id:x.reply_to_message_id,created_at_ms:x.created_at_ms}).collect()),
        }
    }
    pub async fn messages(&self,thread:&str)->Result<Vec<BusinessMessage>,BusinessError> {self.authorize_capability(Some("channel.read"))?;match &self.inner {Scoped::Local{..}=>{let t=thread.to_owned();self.local(false,move|s,a|{let ch=s.thread_channel(&t)?;Ok(s.messages(a,&ch,&t)?.into_iter().map(|x|{let (origin,home)=match x.author.origin {HostedAuthorOrigin::Local=>("local".to_owned(),None),HostedAuthorOrigin::Guest{home_tenant_id}=>("guest".to_owned(),Some(home_tenant_id))};BusinessMessage{id:x.message.id,thread_id:t.clone(),author:BusinessAuthor{kind:kind(x.author.kind),actor_id:x.author.actor_id,owner_principal_id:x.author.owner_principal_id,session_ref:x.author.session_ref,origin,home_tenant_id:home},reply_to_message_id:x.message.reply_to.as_ref().map(|r|r.message_id.clone()),created_at_ms:chrono::DateTime::parse_from_rfc3339(&x.message.timestamp).ok().map(|t|t.timestamp_millis()),body:x.message.text}}).collect())}).await},Scoped::Postgres{business,..}=>Ok(business.list_thread_messages(thread).await?.into_iter().map(|x|BusinessMessage{id:x.id,thread_id:x.thread_id,author:BusinessAuthor{kind:if x.author_kind=="agent" {"agent"} else {"user"}.into(),actor_id:x.author_actor_id,owner_principal_id:x.author_principal_id,session_ref:x.author_session_ref,origin:"local".into(),home_tenant_id:None},body:x.body,reply_to_message_id:x.reply_to_message_id,created_at_ms:x.created_at_ms}).collect())}}
    pub async fn create_channel(&self,key:&str,name:&str)->Result<BusinessChannel,BusinessError>{self.authorize_capability(None)?;match &self.inner {Scoped::Local{..}=>{let(k,n)=(key.to_owned(),name.to_owned());self.local(true,move|s,a|{let x=s.create_channel(a,&k,&n)?;Ok(BusinessChannel{id:x.channel_id,name:x.title})}).await},Scoped::Postgres{business,..}=>{let x=business.create_channel(name,key).await?;Ok(BusinessChannel{id:x.id,name:x.name})}}}
    pub async fn create_thread(&self,key:&str,channel:&str,title:&str)->Result<BusinessThread,BusinessError>{self.authorize_capability(Some("channel.post"))?;match &self.inner {Scoped::Local{..}=>{let(k,c,t)=(key.to_owned(),channel.to_owned(),title.to_owned());self.local(true,move|s,a|{let x=s.create_thread(a,&k,&c,&t)?;Ok(BusinessThread{id:x.thread_id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id})}).await},Scoped::Postgres{business,..}=>{let x=business.create_thread(channel,title,key).await?;Ok(BusinessThread{id:x.id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id})}}}
    pub async fn create_rooted_thread(&self,key:&str,channel:&str,title:&str,root:&str)->Result<BusinessThread,BusinessError>{
        self.authorize_capability(Some("channel.post"))?;
        match &self.inner {
            Scoped::Local{..}=>{let(k,c,t,r)=(key.to_owned(),channel.to_owned(),title.to_owned(),root.to_owned());self.local(true,move|s,a|{let x=s.create_thread_from_message(a,&k,&c,&t,&r)?;Ok(BusinessThread{id:x.thread_id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id})}).await},
            Scoped::Postgres{business,..}=>{let x=business.create_rooted_thread(channel,title,key,root).await?;Ok(BusinessThread{id:x.id,channel_id:x.channel_id,title:x.title,root_message_id:x.root_message_id})},
        }
    }
    pub async fn send_thread(&self,key:&str,thread:&str,body:&str)->Result<BusinessMessage,BusinessError>{self.send_thread_reply(key,thread,body,None).await}
    pub async fn send_thread_reply(&self,key:&str,thread:&str,body:&str,reply:Option<&str>)->Result<BusinessMessage,BusinessError>{self.authorize_capability(Some("channel.post"))?;match &self.inner {Scoped::Local{..}=>{let(k,t,b,r)=(key.to_owned(),thread.to_owned(),body.to_owned(),reply.map(str::to_owned));self.local(true,move|s,a|{let ch=s.thread_channel(&t)?;let x=s.post_thread_reply(a,&k,&ch,&t,&b,r.as_deref())?;Ok(BusinessMessage{id:x.id,thread_id:t,author:actor_author(a),reply_to_message_id:x.reply_to.as_ref().map(|r|r.message_id.clone()),created_at_ms:chrono::DateTime::parse_from_rfc3339(&x.timestamp).ok().map(|t|t.timestamp_millis()),body:x.text})}).await},Scoped::Postgres{business,actor}=>{let x=business.send_thread_reply(thread,body,key,reply).await?;Ok(BusinessMessage{id:x.id,thread_id:x.thread_id,author:actor_author(actor),body:x.body,reply_to_message_id:x.reply_to_message_id,created_at_ms:x.created_at_ms})}}}
}
fn kind(k:ChatActorKind)->String {match k {ChatActorKind::User=>"user",ChatActorKind::Agent=>"agent"}.into()}
fn actor_author(a:&ChatActor)->BusinessAuthor {BusinessAuthor{kind:kind(a.kind),actor_id:a.actor_id.clone(),owner_principal_id:a.owner_principal_id.clone(),session_ref:a.session_ref.clone(),origin:"local".into(),home_tenant_id:None}}


#[cfg(test)]
mod local_effect_tests {
    use super::*;
    use better_auth::{AuthConfig,prelude::HttpMethod,server_api::EndpointInput};
    use std::{os::unix::fs::PermissionsExt,time::Instant};

    fn config()->AuthConfig { AuthConfig::new("synthetic-secret-0123456789abcdef").base_url("http://localhost:12345".to_owned()).base_path("/auth") }
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn real_login_fenced_effect_and_revocation() {
        let tmp=tempfile::tempdir().unwrap();
        std::fs::set_permissions(tmp.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let root=tmp.path().join("host");
        let status=crate::bootstrap::initialize_new(&root,config(),crate::bootstrap::BootstrapOwner{email:"fixture@example.invalid",name:"Fixture",password:"synthetic-password-123",organization_name:"Fixture",organization_slug:"fixture"}).await.unwrap();
        let handles=crate::bootstrap::open_ready(&root).await.unwrap();
        let tenant=TenantId::parse(status.tenant_id.as_deref().unwrap()).unwrap();
        let organization=status.organization_id.clone().unwrap();
        let principal=status.owner_id.unwrap();
        let (_,runtime)=handles.tenants.resolve(&principal,&tenant).await.unwrap();
        let membership=handles.tenants.membership_id(&principal,&tenant).await.unwrap();
        // A symlink in an ancestor creates an alternative spelling of the same
        // private root (as macOS /var and /private/var do). The final identity
        // file remains non-symlinked and pinned by inode.
        let alias=tmp.path().join("parent-alias");
        std::os::unix::fs::symlink(tmp.path(),&alias).unwrap();
        let identity=crate::identity::IdentityStore::open(alias.join("host").join("identity.sqlite")).await.unwrap();
        assert_ne!(identity.path(),root.canonicalize().unwrap().join("identity.sqlite"));
        assert!(identity.matches_effect_root(&root.canonicalize().unwrap()));
        // SQLite NOFOLLOW rejects ancestor symlinks even when the file is the
        // same pinned inode. The gated open must use the validated real path.
        let alias_error=rusqlite::Connection::open_with_flags(identity.path(),rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).err().expect("fixture alias must be rejected by SQLite NOFOLLOW");
        assert!(matches!(alias_error,rusqlite::Error::SqliteFailure(code,_) if code.extended_code==rusqlite::ffi::SQLITE_CANTOPEN_SYMLINK));

        assert!(!identity.matches_effect_root(&tmp.path().join("foreign")));
        // An observed replacement cannot inherit the retained identity proof.
        // Everything here is confined to this synthetic temporary fixture.
        let identity_path=root.join("identity.sqlite");
        let held_path=root.join("identity-held.sqlite");
        std::fs::rename(&identity_path,&held_path).unwrap();
        std::fs::write(&identity_path,b"synthetic replacement").unwrap();
        std::fs::set_permissions(&identity_path,std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!identity.matches_effect_root(&root.canonicalize().unwrap()));
        std::fs::remove_file(&identity_path).unwrap();
        std::fs::rename(&held_path,&identity_path).unwrap();
        assert!(identity.matches_effect_root(&root.canonicalize().unwrap()));


        let authority=LocalSessionAuthority::new(config(),&identity).await.unwrap();
        let signed=authority.auth().call_endpoint(HttpMethod::Post,"/sign-in/email",EndpointInput{body:Some(serde_json::json!({"email":"fixture@example.invalid","password":"synthetic-password-123"})),..Default::default()}).await.unwrap();
        let cookie=signed.headers.get_all("set-cookie").find_map(|v|v.split(';').next().filter(|v|v.contains("session_token="))).unwrap().to_owned();
        let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::COOKIE,cookie.parse().unwrap());
        let proof=authority.authenticate(&headers).await.unwrap().unwrap();
        let actor=ChatActor{kind:ChatActorKind::User,actor_id:principal.clone(),owner_principal_id:principal.clone(),membership_instance:membership.clone(),session_ref:None};
        let ledger=BusinessLedger::open_local(Arc::new(HostLease::acquire(&root).unwrap()),authority);
        let foreign_root=tmp.path().join("foreign");
        std::fs::create_dir(&foreign_root).unwrap();
        std::fs::set_permissions(&foreign_root,std::fs::Permissions::from_mode(0o700)).unwrap();
        let foreign_catalog=crate::TenantCatalog::initialize(foreign_root.join("catalog")).unwrap();
        let foreign_runtime=foreign_catalog.bootstrap(&tenant).unwrap();
        assert!(matches!(ledger.bind_local(foreign_runtime,actor.clone(),proof.clone()),Err(BusinessError::Unavailable)));
        let scope=Arc::new(ledger.bind_local(runtime,actor,proof).unwrap());
        let marker_catalog=crate::TenantCatalog::open(root.join("catalog")).unwrap();
        let marker_runtime=marker_catalog.resolve(&tenant).unwrap();
        let marker_db=marker_runtime.open_database().unwrap();
        let original_marker:String=marker_db.query_row("SELECT token FROM pharos_provision_marker",[],|r|r.get(0)).unwrap();
        marker_db.execute("UPDATE pharos_provision_marker SET token='fixture-wrong-marker'",[]).unwrap();
        assert_eq!(scope.create_channel("wrong-marker","must-not-exist").await,Err(BusinessError::Unavailable));
        marker_db.execute("UPDATE pharos_provision_marker SET token=?1",[original_marker]).unwrap();
        assert!(!scope.channels().await.unwrap().iter().any(|c|c.name=="must-not-exist"));
        let ch=scope.create_channel("key-channel","channel").await.unwrap();
        assert_eq!(scope.create_channel("key-channel","channel").await.unwrap(),ch);
        let th=scope.create_thread("key-thread",&ch.id,"thread").await.unwrap();
        let msg=scope.send_thread("key-message",&th.id,"hello").await.unwrap();
        assert_eq!(scope.messages(&th.id).await.unwrap(),vec![msg]);
        let Backend::Local{gate,..}=&ledger.backend else {panic!("local")};
        let permits=gate.clone().acquire_many_owned(16).await.unwrap();
        assert_eq!(scope.create_channel("overload","must-not-exist").await,Err(BusinessError::Unavailable));
        drop(permits);
        assert!(!scope.channels().await.unwrap().iter().any(|c|c.name=="must-not-exist"));
        let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();
        let (release_tx,release_rx)=std::sync::mpsc::channel::<()>();
        let timed_scope=scope.clone();
        let timed=tokio::spawn(async move {timed_scope.local_deadline(true,Duration::from_millis(100),move|store,actor|{let _=entered_tx.send(());release_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|crate::Error::InvalidPath)?;store.create_channel(actor,"timeout-key","once")?;Ok(())}).await});
        tokio::time::timeout(Duration::from_secs(2),entered_rx).await.unwrap().unwrap();
        assert_eq!(timed.await.unwrap(),Err(BusinessError::UnknownCommit));
        release_tx.send(()).unwrap();
        // The permit is returned only when the detached effect has committed.
        tokio::time::timeout(Duration::from_secs(2),async {while gate.available_permits()!=16{tokio::task::yield_now().await}}).await.unwrap();
        let replay=scope.create_channel("timeout-key","once").await.unwrap();
        let rows=scope.channels().await.unwrap();
        assert_eq!(rows.iter().filter(|v|v.name=="once").count(),1);
        assert!(rows.iter().any(|v|v.id==replay.id));

        // Registry proves the bearer; Channel membership remains a separate
        // checked chat grant. No token is passed to the child or printed.
        struct FixtureAuthority { tenant:String,principal:String,membership:String }
        impl crate::agents::Authority for FixtureAuthority {
            fn membership_current(&self,t:&str,p:&str,m:&str)->bool {t==self.tenant && p==self.principal && m==self.membership}
            fn is_admin(&self,t:&str,p:&str,m:&str)->bool {self.membership_current(t,p,m)}
        }
        let catalog=crate::TenantCatalog::open(root.join("catalog")).unwrap();
        let agent_runtime=catalog.resolve(&tenant).unwrap();
        let fixture_auth=FixtureAuthority{tenant:tenant.as_str().into(),principal:principal.clone(),membership:membership.clone()};
        let mut registry=crate::agents::Registry::open(&agent_runtime).unwrap();
        let expires=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64+300;
        let (registered,token)=registry.register(&fixture_auth,&crate::agents::User{principal:&principal,membership:&membership},"fixture agent",None,None,expires,&["channel.post".into()]).unwrap();
        assert!(registry.credential_proof(&token,"channel.read").is_err());
        let proof=registry.credential_proof(&token,"channel.post").unwrap();
        let target=proof.actor();
        let owner=ChatActor{kind:ChatActorKind::User,actor_id:principal.clone(),owner_principal_id:principal.clone(),membership_instance:membership.clone(),session_ref:None};
        agent_runtime.collaboration().unwrap().set_member(&owner,&ch.id,&target,"reviewer",true).unwrap();
        let agent_scope=Arc::new(ledger.bind_local_agent(agent_runtime,proof).unwrap());
        assert_eq!(agent_scope.channels().await,Err(BusinessError::Denied));
        assert_eq!(agent_scope.create_channel("forbidden-agent","bad").await,Err(BusinessError::Denied));
        let first=agent_scope.create_thread("agent-key",&ch.id,"agent-thread").await.unwrap();
        assert_eq!(agent_scope.create_thread("agent-key",&ch.id,"agent-thread").await.unwrap(),first);
        let exp_runtime=catalog.resolve(&tenant).unwrap();
        let exp_db=exp_runtime.open_database().unwrap();
        exp_db.execute("UPDATE ag_agent SET expires=0 WHERE id=?1",[&registered.id]).unwrap();
        assert_eq!(agent_scope.create_thread("expired-agent",&ch.id,"denied").await,Err(BusinessError::NotFound));
        exp_db.execute("UPDATE ag_agent SET expires=?1 WHERE id=?2",rusqlite::params![expires,registered.id]).unwrap();
        drop(exp_db);
        let check_runtime=catalog.resolve(&tenant).unwrap();
        check_runtime.collaboration().unwrap().set_member(&owner,&ch.id,&target,"reviewer",false).unwrap();
        assert_eq!(agent_scope.create_thread("no-channel-grant",&ch.id,"denied").await,Err(BusinessError::NotFound));
        check_runtime.collaboration().unwrap().set_member(&owner,&ch.id,&target,"reviewer",true).unwrap();

        drop(registry);
        // Real independent process observes registry writer contention before
        // revoking the exact registered synthetic agent.
        let (agent_started_tx,agent_started_rx)=tokio::sync::oneshot::channel();
        let (agent_release_tx,agent_release_rx)=std::sync::mpsc::channel::<()>();
        let work_scope=agent_scope.clone();let channel_id=ch.id.clone();
        let running=tokio::spawn(async move {work_scope.local(true,move|store,actor|{let _=agent_started_tx.send(());agent_release_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|crate::Error::InvalidPath)?;store.create_thread(actor,"agent-barrier",&channel_id,"agent-during-revoke")?;Ok(())}).await});
        tokio::time::timeout(Duration::from_secs(2),agent_started_rx).await.unwrap().unwrap();
        let agent_marker=tmp.path().join("agent-writer-started");
        let agent_db=root.join("catalog").join("tenants").join(tenant.as_str()).join("tenant.sqlite3");
        let child=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","business::ledger::local_effect_tests::agent_revoke_child","--ignored"]).env("PHAROS_FENCE_AGENT_DB",agent_db).env("PHAROS_FENCE_AGENT_ID",&registered.id).env("PHAROS_FENCE_AGENT_MARKER",&agent_marker).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        struct OwnedChild(std::process::Child);
        impl Drop for OwnedChild {fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}}
        let mut agent_child=OwnedChild(child);let wait=Instant::now();
        while !agent_marker.exists() && wait.elapsed()<Duration::from_secs(3){tokio::time::sleep(Duration::from_millis(10)).await;}
        assert!(agent_marker.exists());assert!(agent_child.0.try_wait().unwrap().is_none());
        agent_release_tx.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2),running).await.unwrap().unwrap().is_ok());
        let until=Instant::now()+Duration::from_secs(3);
        let status=loop {if let Some(status)=agent_child.0.try_wait().unwrap(){break status;}assert!(Instant::now()<until);tokio::time::sleep(Duration::from_millis(10)).await;};
        assert!(status.success());
        assert_eq!(agent_scope.create_thread("agent-after-revoke",&ch.id,"denied").await,Err(BusinessError::NotFound));
        // Expiry is checked at lock-held effect admission. A previously
        // authenticated proof cannot start an effect after its row expires.
        let sessions=rusqlite::Connection::open(root.join("identity.sqlite")).unwrap();
        sessions.execute("UPDATE session SET expiresAt='2000-01-01 00:00:00' WHERE userId=?1",[&principal]).unwrap();
        assert_eq!(scope.create_channel("expired-key","expired").await,Err(BusinessError::Denied));
        sessions.execute("UPDATE session SET expiresAt=strftime('%Y-%m-%d %H:%M:%f','now','+2 seconds') WHERE userId=?1",[&principal]).unwrap();
        let (admitted_tx,admitted_rx)=tokio::sync::oneshot::channel();
        let (continue_tx,continue_rx)=std::sync::mpsc::channel::<()>();
        let admitted_scope=scope.clone();
        let admitted=tokio::spawn(async move {admitted_scope.local(true,move|store,actor|{let _=admitted_tx.send(());continue_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|crate::Error::InvalidPath)?;store.create_channel(actor,"admitted-key","admitted")?;Ok(())}).await});
        tokio::time::timeout(Duration::from_secs(2),admitted_rx).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(2300)).await;
        continue_tx.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2),admitted).await.unwrap().unwrap().is_ok());
        sessions.execute("UPDATE session SET expiresAt=strftime('%Y-%m-%d %H:%M:%f','now','+1 day') WHERE userId=?1",[&principal]).unwrap();
        assert_eq!(scope.channels().await.unwrap().iter().filter(|v|v.name=="admitted").count(),1);
        // Keep a real fenced effect in flight while an independent process
        // attempts to delete the membership in the same SQLite identity file.
        let (started_tx,started_rx)=tokio::sync::oneshot::channel();
        let (finish_tx,finish_rx)=std::sync::mpsc::channel::<()>();
        let effect_scope=scope.clone();
        let effect=tokio::spawn(async move {effect_scope.local(true,move|store,actor|{let _=started_tx.send(());finish_rx.recv_timeout(Duration::from_secs(5)).map_err(|_|crate::Error::InvalidPath)?;store.create_channel(actor,"during-revoke","barrier")?;Ok(())}).await});
        tokio::time::timeout(Duration::from_secs(2),started_rx).await.unwrap().unwrap();
        let marker=tmp.path().join("writer-started");
        let exe=std::env::current_exe().unwrap();
        let child=std::process::Command::new(exe).args(["--exact","business::ledger::local_effect_tests::membership_writer_child","--ignored"])
            .env("PHAROS_FENCE_CHILD_DB",root.join("identity.sqlite"))
            .env("PHAROS_FENCE_CHILD_MEMBER",&membership)
            .env("PHAROS_FENCE_CHILD_MARKER",&marker)
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}}
        let mut child=ChildGuard(child);
        let started=Instant::now();
        while !marker.exists() && started.elapsed()<Duration::from_secs(3){tokio::time::sleep(Duration::from_millis(10)).await;}
        assert!(marker.exists());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(child.0.try_wait().unwrap().is_none());
        finish_tx.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2),effect).await.unwrap().unwrap().is_ok());
        let deadline=Instant::now()+Duration::from_secs(3);
        let status=loop {if let Some(status)=child.0.try_wait().unwrap(){break status;}assert!(Instant::now()<deadline);tokio::time::sleep(Duration::from_millis(10)).await;};
        assert!(status.success());
        assert_eq!(scope.send_thread("after-revoke",&th.id,"denied").await,Err(BusinessError::Denied));
        // Rejoin has a new membership instance; the old opaque agent proof
        // remains denied even for the same principal and organization.
        let db=rusqlite::Connection::open(root.join("identity.sqlite")).unwrap();
        db.execute("INSERT INTO member (id,organizationId,userId,role,createdAt) VALUES (?1,?2,?3,'member',strftime('%Y-%m-%d %H:%M:%f','now'))",rusqlite::params!["fixture-rejoined",organization,principal]).unwrap();
        assert_eq!(agent_scope.create_thread("stale-agent",&ch.id,"denied").await,Err(BusinessError::Denied));


    }    #[test]
    #[ignore = "spawned only by the owned local identity fence fixture"]
    fn membership_writer_child() {
        let path=std::env::var_os("PHAROS_FENCE_CHILD_DB").expect("owned fixture database");
        let member=std::env::var("PHAROS_FENCE_CHILD_MEMBER").expect("synthetic membership");
        let marker=std::env::var_os("PHAROS_FENCE_CHILD_MARKER").expect("owned fixture marker");
        let c=rusqlite::Connection::open(path).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        let blocked=c.execute_batch("BEGIN IMMEDIATE").unwrap_err();
        assert!(matches!(blocked,rusqlite::Error::SqliteFailure(e,_) if e.code==rusqlite::ErrorCode::DatabaseBusy));
        std::fs::write(marker,b"busy").unwrap();
        c.busy_timeout(Duration::from_secs(4)).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(c.execute("DELETE FROM member WHERE id=?1",[member]).unwrap(),1);
        c.execute_batch("COMMIT").unwrap();
    }
    #[test]
    #[ignore = "spawned only by owned agent gate fixture"]
    fn agent_revoke_child() {
        let path=std::env::var_os("PHAROS_FENCE_AGENT_DB").expect("owned agent database");
        let id=std::env::var("PHAROS_FENCE_AGENT_ID").expect("synthetic agent");
        let marker=std::env::var_os("PHAROS_FENCE_AGENT_MARKER").expect("owned marker");
        let c=rusqlite::Connection::open(path).unwrap();c.busy_timeout(Duration::ZERO).unwrap();
        let blocked=c.execute_batch("BEGIN IMMEDIATE").unwrap_err();
        assert!(matches!(blocked,rusqlite::Error::SqliteFailure(e,_) if e.code==rusqlite::ErrorCode::DatabaseBusy));
        std::fs::write(marker,b"busy").unwrap();c.busy_timeout(Duration::from_secs(4)).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();assert_eq!(c.execute("UPDATE ag_agent SET revoked=1 WHERE id=?1",[id]).unwrap(),1);c.execute_batch("COMMIT").unwrap();
    }

}

/// Agent posting over the generic agent registry: token, capability, current
/// channel membership and the business write all resolve inside the transaction.
pub async fn pg_agent_channel_send(checked:&crate::identity::PgIdentityStore,tenant:&TenantId,token:&str,ch:&str,body:&str,key:&str)->Result<BusinessChannelMessage,BusinessError>{
    let (registry,proof)=super::store::generic_agent_registry::GenericAgentRegistry::open_agent(checked,tenant,token,"channel.post").await.map_err(|e|match e {super::store::Error::Invalid=>BusinessError::Invalid,super::store::Error::Denied=>BusinessError::Denied,super::store::Error::Conflict=>BusinessError::Conflict,super::store::Error::MissingCapability=>BusinessError::MissingCapability,_=>BusinessError::Unavailable})?;
    Ok(pg_channel_message(registry.channel_send(&proof,ch,body,key).await.map_err(|e|match e {super::store::Error::Invalid=>BusinessError::Invalid,super::store::Error::Denied=>BusinessError::Denied,super::store::Error::Conflict=>BusinessError::Conflict,super::store::Error::MissingCapability=>BusinessError::MissingCapability,_=>BusinessError::Unavailable})?))
}
/// Owner-session channel enrollment for one registered agent.
pub async fn pg_agent_channel_membership(checked:&crate::identity::PgIdentityStore,tenant:&TenantId,proof:&crate::identity::PgAuthenticatedSession,ch:&str,agent:&str,add:bool)->Result<(),BusinessError>{
    let (registry,actor)=super::store::generic_agent_registry::GenericAgentRegistry::open_user(checked,tenant,proof).await.map_err(|e|match e {super::store::Error::Invalid=>BusinessError::Invalid,super::store::Error::Denied=>BusinessError::Denied,super::store::Error::Conflict=>BusinessError::Conflict,super::store::Error::MissingCapability=>BusinessError::MissingCapability,_=>BusinessError::Unavailable})?;
    let key=format!("agent-channel:{}:{}",ch.len(),ch);
    let out=if add {registry.put_channel_membership(&actor,ch,agent,&key).await}else{registry.remove_channel_membership(&actor,ch,agent).await};
    out.map_err(|e|match e {super::store::Error::Invalid=>BusinessError::Invalid,super::store::Error::Denied=>BusinessError::Denied,super::store::Error::Conflict=>BusinessError::Conflict,super::store::Error::MissingCapability=>BusinessError::MissingCapability,_=>BusinessError::Unavailable})
}
/// Channel-main DTO. Guest origin is intentionally unavailable in this slice.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct BusinessMember {pub principal_id:String,pub membership_id:String,pub role:String,pub display_name:Option<String>,pub kind:String,pub actor_id:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct BusinessChannelMessage {pub id:String,pub channel_id:String,pub author:BusinessAuthor,pub body:String,pub reply_to_message_id:Option<String>,pub created_at_ms:i64}
fn pg_channel_message(x:super::store::channel_stream_domain::ChannelMessage)->BusinessChannelMessage {
    BusinessChannelMessage{id:x.id,channel_id:x.channel,body:x.body,reply_to_message_id:x.reply,created_at_ms:x.created_at_ms,author:BusinessAuthor{kind:if x.kind=="human"{"user".into()}else{"agent".into()},actor_id:x.actor,owner_principal_id:x.owner,session_ref:x.session,origin:"local".into(),home_tenant_id:None}}
}
impl BusinessScope {
    /// PG-only same-tenant human Session slice. `None` from storage means missing cursor.
    /// Active channel members with a still-current membership instance.
    pub async fn pg_channel_members(&self,ch:&str)->Result<Vec<BusinessMember>,BusinessError>{
        match &self.inner {
            Scoped::Postgres{business,..}=>business.list_channel_members(ch).await.map(|rows|rows.into_iter().map(|m|BusinessMember{principal_id:m.principal_id,membership_id:m.membership_id,role:m.role,display_name:m.display_name,kind:m.kind,actor_id:m.actor_id}).collect()).map_err(BusinessError::from),
            _=>Err(BusinessError::Unavailable),
        }
    }
    pub async fn pg_channel_page(&self,ch:&str,before:Option<&str>,after:Option<&str>,limit:u32)->Result<Vec<BusinessChannelMessage>,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.channel_page(ch,before,after,limit).await?.ok_or(BusinessError::NotFound)?.into_iter().map(pg_channel_message).collect()),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_channel_send(&self,ch:&str,body:&str,key:&str)->Result<BusinessChannelMessage,BusinessError>{
        self.authorize_capability(Some("channel.post"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(pg_channel_message(business.channel_send(ch,body,key,None).await?)),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_channel_reply(&self,ch:&str,body:&str,key:&str,reply:Option<&str>)->Result<BusinessChannelMessage,BusinessError>{
        self.pg_channel_reply_with_origin(ch,body,key,reply,None).await
    }
    pub async fn pg_channel_reply_with_origin(&self,ch:&str,body:&str,key:&str,reply:Option<&str>,origin:Option<&crate::business::ClientOrigin>)->Result<BusinessChannelMessage,BusinessError>{
        self.authorize_capability(Some("channel.post"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(pg_channel_message(business.channel_send_with_origin(ch,body,key,reply,origin).await?)),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_channel_request(&self,ch:&str,key:&str)->Result<BusinessChannelMessage,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {Scoped::Postgres{business,..}=>business.channel_request(ch,key).await?.map(pg_channel_message).ok_or(BusinessError::NotFound),_=>Err(BusinessError::MissingCapability)}
    }
}

impl BusinessScope {
    /// Only framework-authenticated same-pool human sessions can reach this PG slice.
    pub async fn pg_human_create(&self,ch:&str,thread:&str,key:&str,spec:&crate::human_requests::Spec)->Result<crate::human_requests::Request,BusinessError>{
        self.authorize_capability(Some("channel.post"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.generic_human_create(ch,thread,key,spec).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_human_list(&self,ch:&str,thread:Option<&str>)->Result<Vec<crate::human_requests::Request>,BusinessError>{
        self.authorize_capability(Some("channel.read"))?;
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.generic_human_list(ch,thread).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_human_decide(&self,ch:&str,id:&str,revision:i64,key:&str,answer:&crate::human_requests::Answer)->Result<crate::human_requests::Decision,BusinessError>{
        self.authorize_capability(Some("channel.post"))?;
        match &self.inner {Scoped::Postgres{business,..}=>business.generic_human_decide(ch,id,revision,key,answer).await?.ok_or(BusinessError::NotFound),_=>Err(BusinessError::MissingCapability)}
    }
}

impl BusinessScope {
    /// PG human-only v8 increment. Full reviewer and Agent parity remains open.
    pub async fn pg_resolve_membership(&self,principal:&str)->Result<String,BusinessError> {
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.resolve_membership(principal).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_change_human_member(&self,channel:&str,target_membership:&str,role:&str,enabled:bool,key:&str)->Result<(),BusinessError> {
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.change_human_member(channel,target_membership,role,enabled,key).await?),_=>Err(BusinessError::MissingCapability)}
    }
}

#[cfg(feature="superagent")]
#[cfg(feature = "superagent")]
impl BusinessScope {
    pub async fn pg_superagent_list(&self)->Result<Vec<crate::business::SuperAgentBinding>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_list().await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_single(&self,channel:&str)->Result<Option<crate::business::SuperAgentBinding>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_single(channel).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_direct_send(&self,channel:&str,key:&str,body:&str,actions:&[String],threads:&[String])->Result<crate::business::DirectChatReceipt,BusinessError>{
        self.pg_superagent_direct_send_with_origin(channel,key,body,actions,threads,None).await
    }
    pub async fn pg_superagent_direct_send_with_origin(&self,channel:&str,key:&str,body:&str,actions:&[String],threads:&[String],origin:Option<&crate::business::ClientOrigin>)->Result<crate::business::DirectChatReceipt,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_direct_send_with_origin(channel,key,body,actions,threads,origin).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_direct_messages(&self,channel:&str,latest:bool,position:Option<i64>,limit:u32)->Result<crate::business::DirectChatPage,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_direct_messages(channel,latest,position,limit).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_direct_request(&self,channel:&str,request:&str)->Result<Option<crate::business::SuperAgentRunView>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_direct_request(channel,request).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_run_status(&self,channel:&str,run:&str)->Result<Option<crate::business::SuperAgentRunView>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_run_status(channel,run).await?),_=>Err(BusinessError::MissingCapability)}
    }
}

impl BusinessScope {
    pub async fn pg_is_tenant_admin(&self)->Result<bool,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.is_tenant_admin().await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_issue_worker_grant(&self,channel:&str,grant:&str,node:&str,session:&str,project:Option<&str>,expires_ms:i64,revision:i64)->Result<bool,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.issue_worker_grant(channel,grant,node,session,project,expires_ms,revision).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_settings_get(&self)->Result<Option<u8>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_settings_get().await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_superagent_settings_set(&self,percent:Option<u8>)->Result<Option<u8>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.superagent_settings_set(percent).await?),_=>Err(BusinessError::MissingCapability)}
    }
}

impl BusinessScope {
    pub async fn pg_coordinator_human_list(&self,ch:&str)->Result<Vec<crate::human_requests::Request>,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.coordinator_human_list(ch).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_coordinator_human_view(&self,ch:&str,id:&str,revision:i64,hash:&str)->Result<(),BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.coordinator_human_view(ch,id,revision,hash).await?),_=>Err(BusinessError::MissingCapability)}
    }
    pub async fn pg_coordinator_human_decide(&self,ch:&str,id:&str,revision:i64,hash:&str,key:&str,answer:&crate::human_requests::Answer)->Result<String,BusinessError>{
        match &self.inner {Scoped::Postgres{business,..}=>Ok(business.coordinator_human_decide(ch,id,revision,hash,key,answer).await?),_=>Err(BusinessError::MissingCapability)}
    }
}
