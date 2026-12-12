//! Unmounted PG business transaction core. Requires a separately validated schema capability.
use better_auth::seaorm::sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement, TransactionTrait, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error { Invalid, Denied, Conflict, Unavailable, UnknownCommit, MissingCapability }
pub(super) type Result<T> = std::result::Result<T, Error>;
pub(super) fn stmt(sql: &str, values: Vec<Value>) -> Statement { Statement::from_sql_and_values(DbBackend::Postgres, sql, values) }
fn valid(s: &str) -> bool { !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control) }
fn fingerprint(parts: &[&str]) -> String {
    let mut h=Sha256::new(); h.update(b"pharos-business-v1\0");
    for p in parts { h.update((p.len() as u64).to_be_bytes()); h.update(p.as_bytes()); }
    format!("{:x}",h.finalize())
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct TaskRow { pub thread_id:String,pub channel_id:String,pub objective:String,pub state:String,pub revision:i64,pub result:Option<String>,pub review_policy:String }
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct ThreadMessageRow { pub id:String,pub channel:String,pub body:String,pub kind:String,pub actor:String,pub owner:String,pub session:Option<String>,pub reply:Option<String>,pub created_at_ms:i64 }
fn thread_message_row(r:&better_auth::seaorm::sea_orm::QueryResult)->Result<ThreadMessageRow> {
    let kind:String=r.try_get("","author_kind").map_err(|_|Error::Unavailable)?;
    if !matches!(kind.as_str(),"human"|"agent") { return Err(Error::Unavailable) }
    Ok(ThreadMessageRow{id:r.try_get("","message_id").map_err(|_|Error::Unavailable)?,channel:r.try_get("","channel_id").map_err(|_|Error::Unavailable)?,body:r.try_get("","body").map_err(|_|Error::Unavailable)?,kind,actor:r.try_get("","author_actor_id").map_err(|_|Error::Unavailable)?,owner:r.try_get("","author_principal").map_err(|_|Error::Unavailable)?,session:r.try_get("","author_session_ref").map_err(|_|Error::Unavailable)?,reply:r.try_get("","reply_id").map_err(|_|Error::Unavailable)?,created_at_ms:r.try_get("","created_at_ms").map_err(|_|Error::Unavailable)?})
}
fn task_row(row:&better_auth::seaorm::sea_orm::QueryResult)->Result<TaskRow> {
    let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
    if !matches!(state.as_str(),"ready"|"queued"|"running"|"awaiting_review"|"completed"|"failed"|"cancel_requested"|"cancelled"|"uncertain") {return Err(Error::Unavailable)}
    Ok(TaskRow {thread_id:row.try_get("","thread_id").map_err(|_|Error::Unavailable)?,channel_id:row.try_get("","channel_id").map_err(|_|Error::Unavailable)?,objective:row.try_get("","objective").map_err(|_|Error::Unavailable)?,state,revision:row.try_get("","revision").map_err(|_|Error::Unavailable)?,result:row.try_get("","result").map_err(|_|Error::Unavailable)?,review_policy:row.try_get("","review_policy").map_err(|_|Error::Unavailable)?})
}
#[cfg(feature = "superagent")]
fn superagent_status_name(status:&str)->Option<&'static str>{match status{"ready"=>Some("accepted"),"running"|"modeling"=>Some("running"),"waiting_human"=>Some("waiting"),"completed"=>Some("completed"),"expired"|"failed"=>Some("failed"),"unknown"=>Some("uncertain"),_=>None}}
#[cfg(feature = "superagent")]
fn superagent_direct_key(value:&str)->bool {!value.is_empty()&&value!="."&&value!=".."&&value.len()<=128&&value.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'~'))}
macro_rules! with_tx {
    ($owner:expr, $tx:ident, $body:block) => {{
        let owned=tokio::time::timeout(std::time::Duration::from_secs(10),$owner.db.begin()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
        let $tx=&owned;
        let outcome=tokio::time::timeout(std::time::Duration::from_secs(30),async $body).await.unwrap_or(Err(Error::Unavailable));
        match outcome {
            Ok(value) => { tokio::time::timeout(std::time::Duration::from_secs(15),owned.commit()).await.map_err(|_|Error::UnknownCommit)?.map_err(|_|Error::UnknownCommit)?; Ok(value) }
            Err(error) => { if !matches!(tokio::time::timeout(std::time::Duration::from_secs(5),owned.rollback()).await, Ok(Ok(()))) { return Err(Error::Unavailable) } Err(error) }
        }
    }};
}
#[derive(Clone)]
pub(super) struct Actor { pub principal: String, pub membership: String }
/// Not constructible by callers: the final initializer must issue this only after
/// fixed business catalog/ACL, identity v2, mapping, role and nonce validation.
/// No public pool, caller-provided schema, or raw transaction callback is exposed.
pub(super) struct CheckedTenant { db: DatabaseConnection, tenant: String, org: String, nonce: String, session:Option<String> }

// This constructor is intentionally test-only until the independently reviewed
// fixed-catalog initializer can mint the capability. It is never Host wiring.
pub(super) fn business_v7_measured_gate()->Result<()> {if super::measured_pg::business() {Ok(())} else {Err(Error::MissingCapability)}} // v8 catalog has not been measured
impl CheckedTenant {
    pub(super) async fn message_author_names(&self, a:&Actor, ids:&[String])->Result<std::collections::HashMap<String,String>> {
        if ids.is_empty() { return Ok(Default::default()); }
        if ids.len()>100 || ids.iter().any(|id|!valid(id)) { return Err(Error::Invalid); }
        let encoded=serde_json::to_string(ids).map_err(|_|Error::Invalid)?;
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT m.message_id,m.channel_id,u.name FROM pharos_business.messages m JOIN pharos_business.channel_members cm ON cm.tenant_id=m.tenant_id AND cm.channel_id=m.channel_id AND cm.principal_id=m.author_principal AND cm.membership_id=m.author_membership AND cm.active JOIN pharos_identity.member im ON im.id=m.author_membership AND im.\"organizationId\"=$2 AND im.\"userId\"=m.author_principal JOIN pharos_identity.\"user\" u ON u.id=m.author_principal WHERE m.tenant_id=$1 AND m.message_id IN (SELECT json_array_elements_text($3::json)) AND im.role IN ('owner','admin','member') AND m.author_kind='human' AND m.author_actor_id=m.author_principal AND m.author_session_ref IS NULL AND (SELECT count(*) FROM pharos_identity.member x WHERE x.\"organizationId\"=$2 AND x.\"userId\"=m.author_principal)=1",vec![self.tenant.clone().into(),self.org.clone().into(),encoded.into()])).await.map_err(|_|Error::Unavailable)?;
            let mut names=std::collections::HashMap::new();
            let mut authorized_channel:Option<String>=None;
            for row in rows {
                let channel:String=row.try_get("","channel_id").map_err(|_|Error::Unavailable)?;
                if let Some(expected)=&authorized_channel {if expected!=&channel{return Err(Error::Denied)}} else {self.channel(tx,a,&channel).await?;authorized_channel=Some(channel);}
                let name:String=row.try_get("","name").map_err(|_|Error::Unavailable)?;
                if !name.trim().is_empty() {names.insert(row.try_get("","message_id").map_err(|_|Error::Unavailable)?,name);}
            }
            Ok(names)
        })
    }
    #[cfg(test)]
    pub(super) fn test_only(db: DatabaseConnection, tenant: &str, org: &str, nonce: &str) -> Self {
        Self { db, tenant: tenant.into(), org: org.into(), nonce: nonce.into(), session:None }
    }
}
/// Validate the independently versioned namespace before publishing a ledger.
pub(super) async fn validate_namespace(checked: &crate::identity::PgIdentityStore) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let identity = crate::control::initializer::checked_identity(checked).await.map_err(|_| Error::Unavailable)?;
        crate::control::PgControlStore::open(checked).await.map_err(|_| Error::Unavailable)?;
        let db = checked.database();
        super::catalog::validate(&db, &identity.1, &identity.2).await?;
        let rows = db.query_all_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_business.manifest", vec![])).await.map_err(|_| Error::Unavailable)?;
        if rows.len() != 1 { return Err(Error::Unavailable); }
        let row = &rows[0];
        let version: i32 = row.try_get("", "format_version").map_err(|_| Error::Unavailable)?;
        let nonce: String = row.try_get("", "nonce").map_err(|_| Error::Unavailable)?;
        let database: String = row.try_get("", "identity_database").map_err(|_| Error::Unavailable)?;
        let owner: String = row.try_get("", "owner_role").map_err(|_| Error::Unavailable)?;
        let app: String = row.try_get("", "app_role").map_err(|_| Error::Unavailable)?;
        if version != 9 || (database, owner, app, nonce) != identity { return Err(Error::Unavailable); }
        Ok(())
    }).await.map_err(|_| Error::Unavailable)?
}
impl CheckedTenant {
    /// Reopens only a validated business namespace on the checked v2 identity
    /// pool. This reserves no tenant and never exposes the underlying pool.
    pub(crate) async fn open(checked: &crate::identity::PgIdentityStore, tenant: &crate::TenantId, principal: &str) -> Result<Self> {
        // Require the measured v7 sources before validating the live same-pool catalog.
        business_v7_measured_gate()?;
        if !valid(principal) { return Err(Error::Invalid) }
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let identity = crate::control::initializer::checked_identity(checked).await.map_err(|_|Error::Unavailable)?;
            let control = crate::control::PgControlStore::open(checked).await.map_err(|_|Error::Unavailable)?;
            let mapping=control.lookup_reserved_tenant(principal,tenant).await.map_err(|e| match e { crate::control::ControlError::Denied => Error::Denied, _ => Error::Unavailable })?;
            let db=checked.database();
            let v2=db.query_one_raw(stmt("SELECT format_version=2 AS value FROM pharos_identity.pharos_identity_manifest",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?.try_get::<bool>("","value").map_err(|_|Error::Unavailable)?;
            if !v2 { return Err(Error::Unavailable) }
            super::catalog::validate(&db,&identity.1,&identity.2).await?;
            let rows=db.query_all_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_business.manifest",vec![])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1 { return Err(Error::Unavailable) }
            let r=&rows[0];
            let version:i32=r.try_get("","format_version").map_err(|_|Error::Unavailable)?;
            let nonce:String=r.try_get("","nonce").map_err(|_|Error::Unavailable)?;
            let database:String=r.try_get("","identity_database").map_err(|_|Error::Unavailable)?;
            let owner:String=r.try_get("","owner_role").map_err(|_|Error::Unavailable)?;
            let app:String=r.try_get("","app_role").map_err(|_|Error::Unavailable)?;
            if version!=9 || (database,owner,app,nonce.clone())!=identity {return Err(Error::Unavailable)}
            Ok(Self{db,tenant:tenant.as_str().into(),org:mapping.organization_id,nonce,session:None})
        }).await.map_err(|_|Error::Unavailable)?
    }
    /// Sealed initializer does not provision or mark any tenant ready.
    pub(crate) async fn initialize(checked:&crate::identity::PgIdentityStore,migration_url:&str)->Result<()> {
        crate::control::initializer::initialize(crate::control::initializer::ComponentKind::Business,checked,crate::control::initializer::MigrationCredential(migration_url)).await.map_err(|_|Error::Unavailable)
    }
    pub(super) fn require_session(&mut self,id:&str) {self.session=Some(id.to_owned());}
    async fn authorize(&self, tx: &DatabaseTransaction, actor: &Actor) -> Result<()> {
        if ![&self.tenant,&self.org,&actor.principal,&actor.membership].iter().all(|v|valid(v)) { return Err(Error::Invalid) }
        tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|Error::Unavailable)?;
        // Lock the exact framework-authenticated session until transaction end.
        // Revocation or expiry before admission denies; after admission the
        // row lock serializes mutation with this effect.
        match &self.session {
            Some(id) => {
                let row=tx.query_one_raw(stmt("SELECT s.id FROM pharos_identity.session s WHERE s.id=$1 AND s.\"userId\"=$2 AND s.\"expiresAt\">clock_timestamp() FOR SHARE OF s",vec![id.clone().into(),actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                if row.is_none() {return Err(Error::Denied)}
            }
            None => {#[cfg(not(test))] return Err(Error::Denied);}
        }

        // The v2 unique constraint is checked on every transaction. A concurrent
        // delete/update of this exact row conflicts with FOR SHARE until commit.
        let rows=tx.query_all_raw(stmt("SELECT m.id,m.role FROM pharos_identity.member m WHERE m.\"organizationId\"=$1 AND m.\"userId\"=$2 ORDER BY m.id LIMIT 2 FOR SHARE",vec![self.org.clone().into(),actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if rows.len()!=1 { return Err(Error::Denied) }
        let member:String=rows[0].try_get("","id").map_err(|_|Error::Unavailable)?;
        let role:String=rows[0].try_get("","role").map_err(|_|Error::Unavailable)?;
        if member!=actor.membership || role.split(',').map(str::trim).any(|r|!matches!(r,"owner"|"admin"|"member")) { return Err(Error::Denied) }
        let row=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce=t.identity_nonce WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' AND i.format_version=2 AND (SELECT count(*) FROM pharos_identity.pharos_identity_manifest)=1 AND EXISTS (SELECT 1 FROM pharos_business.manifest bm WHERE bm.format_version=9 AND bm.identity_nonce=$3::text::uuid AND bm.identity_database=current_database() AND bm.app_role=current_user AND (SELECT count(*) FROM pharos_business.manifest)=1) AND EXISTS (SELECT 1 FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_class r ON r.oid=c.conrelid JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace JOIN pg_catalog.pg_index idx ON idx.indexrelid=c.conindid WHERE idx.indisvalid AND idx.indisready AND idx.indislive AND idx.indisunique AND idx.indimmediate AND NOT idx.indnullsnotdistinct AND n.nspname='pharos_identity' AND r.relname='member' AND c.conname='member_organization_user_unique' AND c.contype='u' AND c.convalidated AND c.conenforced AND NOT c.condeferrable AND c.conkey=ARRAY[(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='organizationId'),(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='userId')]::smallint[]) FOR UPDATE OF t",vec![self.tenant.clone().into(),self.org.clone().into(),self.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if row.is_none() {return Err(Error::Unavailable)}
        Ok(())
    }
    /// Per-owner Super Agent setting on the v4 `user_setting` table. The
    /// transaction rechecks the live session, membership, tenant lifecycle and
    /// business manifest before the value is read or written.
    pub(super) async fn superagent_setting_get(&self,a:&Actor)->Result<Option<u8>> {
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let row=tx.query_one_raw(stmt("SELECT value FROM pharos_superagent.user_setting WHERE tenant=$1 AND principal=$2 AND key='context_compression_percent'",vec![self.tenant.clone().into(),a.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            match row {
                None=>Ok(None),
                Some(row)=>{let value:String=row.try_get("","value").map_err(|_|Error::Unavailable)?;
                    if value.is_empty(){Ok(None)} else {value.parse::<u8>().ok().filter(|v|(1..=100).contains(v)).map(Some).ok_or(Error::Unavailable)}}
            }
        })
    }
    /// `None` resets to the default. DELETE is not granted to the app role, so
    /// reset stores the empty value and readers treat it as unset.
    pub(super) async fn superagent_setting_set(&self,a:&Actor,percent:Option<u8>)->Result<Option<u8>> {
        if percent.is_some_and(|v|!(1..=100).contains(&v)){return Err(Error::Invalid)}
        let value=percent.map(|v|v.to_string()).unwrap_or_default();
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.user_setting(tenant,principal,key,value) VALUES($1,$2,'context_compression_percent',$3) ON CONFLICT(tenant,principal,key) DO UPDATE SET value=excluded.value,updated_at=clock_timestamp()",vec![self.tenant.clone().into(),a.principal.clone().into(),value.into()])).await.map_err(|_|Error::Unavailable)?;
            Ok(percent)
        })
    }
    /// Owner/admin check for tenant-scoped provider credentials.
    pub(super) async fn actor_is_tenant_admin(&self,a:&Actor)->Result<bool> {
        let row=self.db.query_one_raw(stmt("SELECT role FROM pharos_identity.member WHERE id=$1 AND \"userId\"=$2 LIMIT 1",vec![a.membership.clone().into(),a.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let Some(row)=row else{return Ok(false)};
        let role:String=row.try_get("","role").map_err(|_|Error::Unavailable)?;
        Ok(role.split(',').map(str::trim).any(|r|matches!(r,"owner"|"admin")))
    }
    /// Issue or revise a channel worker grant. The grant binds one published
    /// directory session to one active node credential; the channel owner is the
    /// only human allowed to issue it.
    pub(super) async fn issue_worker_grant(&self,a:&Actor,channel:&str,grant:&str,node:&str,session:&str,project:Option<&str>,expires_ms:i64,revision:i64)->Result<bool> {
        if ![channel,grant,node,session].iter().all(|v|valid(v))||project.is_some_and(|p|!valid(p))||revision<=0||expires_ms<=0{return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,channel).await?;
            let role:String=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),channel.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?.try_get("","role").map_err(|_|Error::Unavailable)?;
            if !role.split(',').map(str::trim).any(|r|r=="owner"){return Err(Error::Denied)}
            let node_ok=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_nodes.credentials WHERE tenant=$1 AND node_id=$2 AND NOT revoked FOR SHARE",vec![self.tenant.clone().into(),node.into()])).await.map_err(|_|Error::Unavailable)?;
            if node_ok.is_none(){return Err(Error::Denied)}
            let session_ok=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_directory.sessions WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 FOR SHARE",vec![self.tenant.clone().into(),node.into(),session.into()])).await.map_err(|_|Error::Unavailable)?;
            if session_ok.is_none(){return Err(Error::Invalid)}
            if let Some(project)=project {
                let found=tx.query_one_raw(stmt("SELECT project_id FROM pharos_projects.projects WHERE tenant=$1 AND project_id=$2",vec![self.tenant.clone().into(),project.into()])).await.map_err(|_|Error::Unavailable)?;
                if found.is_none(){return Err(Error::Invalid)}
            }
            let changed=tx.execute_raw(stmt("INSERT INTO pharos_business.worker_grants(tenant_id,channel_id,grant_id,node_id,owner_principal,owner_membership,session_ref,project_ref,expires_at,revision,enabled) VALUES($1,$2,$3,$4,$5,$6,$7,$8,to_timestamp($9::double precision/1000.0),$10,true) ON CONFLICT(tenant_id,channel_id,grant_id) DO UPDATE SET session_ref=excluded.session_ref,project_ref=excluded.project_ref,expires_at=excluded.expires_at,revision=excluded.revision,enabled=true WHERE pharos_business.worker_grants.revision < excluded.revision AND pharos_business.worker_grants.node_id=excluded.node_id AND pharos_business.worker_grants.owner_principal=excluded.owner_principal AND pharos_business.worker_grants.owner_membership=excluded.owner_membership",vec![self.tenant.clone().into(),channel.into(),grant.into(),node.into(),a.principal.clone().into(),a.membership.clone().into(),session.into(),project.map(str::to_owned).into(),expires_ms.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?.rows_affected();
            if changed==1{return Ok(true)}
            let existing=tx.query_one_raw(stmt("SELECT node_id,session_ref,project_ref,revision,enabled FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 FOR SHARE",vec![self.tenant.clone().into(),channel.into(),grant.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            let same_node:String=existing.try_get("","node_id").map_err(|_|Error::Unavailable)?;
            let same_session:String=existing.try_get("","session_ref").map_err(|_|Error::Unavailable)?;
            let same_project:Option<String>=existing.try_get("","project_ref").map_err(|_|Error::Unavailable)?;
            let same_revision:i64=existing.try_get("","revision").map_err(|_|Error::Unavailable)?;
            let enabled:bool=existing.try_get("","enabled").map_err(|_|Error::Unavailable)?;
            if same_node==node&&same_session==session&&same_project.as_deref()==project&&same_revision==revision&&enabled{Ok(false)}else{Err(Error::Conflict)}
        })
    }
    /// Direct conversation entry on the v4 direct tables. The request key is the
    /// `source_intent` identity, so a retry with the same body returns the first
    /// run and a changed body conflicts. Consent and intent rows are inserted in
    /// the same transaction as the run they fund.
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_direct_send(&self,a:&Actor,channel:&str,key:&str,body:&str,actions:&[String],threads:&[String],origin:Option<&super::ClientOrigin>)->Result<(String,String)> {
        if !superagent_direct_key(key)||body.is_empty()||body.len()>16384||body.trim().is_empty(){return Err(Error::Invalid)}
        if actions.len()>4||threads.len()>32||actions.iter().any(|v|!matches!(v.as_str(),"publish_message"|"create_task"|"create_thread"|"dispatch_task"))||actions.iter().any(|v|!valid(v))||threads.iter().any(|v|!valid(v)){return Err(Error::Invalid)}
        let actions_json=serde_json::to_string(actions).map_err(|_|Error::Invalid)?;
        let threads_json=serde_json::to_string(threads).map_err(|_|Error::Invalid)?;
        let consent_doc=serde_json::json!({"actions":actions,"threadIds":threads,"consentId":key,"version":1}).to_string();
        let user_message=crate::superagent::rig_adapter::user_message(body).map_err(|_|Error::Invalid)?;
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,channel).await?;
            let owner=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![self.tenant.clone().into(),channel.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if owner.is_none(){return Err(Error::Denied)}
            let subs=tx.query_all_raw(stmt("SELECT id,version,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,max_steps,max_tools,budget_ms,principal,member FROM pharos_superagent.subscription WHERE tenant=$1 AND channel=$2 AND state='active' ORDER BY id LIMIT 2",vec![self.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            if subs.is_empty(){return Err(Error::MissingCapability)}
            if subs.len()!=1{return Err(Error::Conflict)}
            let sub=&subs[0];
            let principal:String=sub.try_get("","principal").map_err(|_|Error::Unavailable)?;
            let member:String=sub.try_get("","member").map_err(|_|Error::Unavailable)?;
            if principal!=a.principal||member!=a.membership{return Err(Error::Denied)}
            let subscription:String=sub.try_get("","id").map_err(|_|Error::Unavailable)?;
            let version:i64=sub.try_get("","version").map_err(|_|Error::Unavailable)?;
            let agent:String=sub.try_get("","agent").map_err(|_|Error::Unavailable)?;
            let model_ref:String=sub.try_get("","model_ref").map_err(|_|Error::Unavailable)?;
            let revision:String=sub.try_get("","config_revision").map_err(|_|Error::Unavailable)?;
            let digest:String=sub.try_get("","model_config_digest").map_err(|_|Error::Unavailable)?;
            let allow:bool=sub.try_get("","human_allow_members").map_err(|_|Error::Unavailable)?;
            let max_wait:i32=sub.try_get("","human_max_wait_seconds").map_err(|_|Error::Unavailable)?;
            let max_steps:i32=sub.try_get("","max_steps").map_err(|_|Error::Unavailable)?;
            let max_tools:i32=sub.try_get("","max_tools").map_err(|_|Error::Unavailable)?;
            let budget:i64=sub.try_get("","budget_ms").map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.source_consent(tenant,channel,id,version,agent,owner_principal,owner_member,actions,thread_ids,expires_at) VALUES($1,$2,$3,1,$4,$5,$6,ARRAY(SELECT json_array_elements_text($7::json)),ARRAY(SELECT json_array_elements_text($8::json)),clock_timestamp()+interval '1 hour') ON CONFLICT(tenant,channel,id,version) DO NOTHING",vec![self.tenant.clone().into(),channel.into(),key.into(),agent.clone().into(),a.principal.clone().into(),a.membership.clone().into(),actions_json.clone().into(),threads_json.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            let consent=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_superagent.source_consent WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=1 AND agent=$4 AND owner_principal=$5 AND owner_member=$6 AND actions=ARRAY(SELECT json_array_elements_text($7::json)) AND thread_ids=ARRAY(SELECT json_array_elements_text($8::json)) AND NOT revoked",vec![self.tenant.clone().into(),channel.into(),key.into(),agent.clone().into(),a.principal.clone().into(),a.membership.clone().into(),actions_json.clone().into(),threads_json.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if consent.is_none(){return Err(Error::Conflict)}
            let inserted=tx.query_one_raw(stmt("INSERT INTO pharos_superagent.source_intent(tenant,channel,id,agent,kind,actor_principal,actor_member,direct_body,consent_id,consent_version) VALUES($1,$2,$3,$4,'direct',$5,$6,$7,$3,1) ON CONFLICT(tenant,channel,id) DO NOTHING RETURNING id",vec![self.tenant.clone().into(),channel.into(),key.into(),agent.clone().into(),a.principal.clone().into(),a.membership.clone().into(),body.into()])).await.map_err(|_|Error::Unavailable)?;
            if inserted.is_none(){
                let existing=tx.query_one_raw(stmt("SELECT direct_body,agent,actor_principal,actor_member FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND id=$3",vec![self.tenant.clone().into(),channel.into(),key.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
                let direct_body:String=existing.try_get("","direct_body").map_err(|_|Error::Unavailable)?;
                let existing_agent:String=existing.try_get("","agent").map_err(|_|Error::Unavailable)?;
                let existing_principal:String=existing.try_get("","actor_principal").map_err(|_|Error::Unavailable)?;
                let existing_member:String=existing.try_get("","actor_member").map_err(|_|Error::Unavailable)?;
                if direct_body!=body||existing_agent!=agent{return Err(Error::Conflict)}
                if existing_principal!=a.principal||existing_member!=a.membership{return Err(Error::Denied)}
                let prior=tx.query_one_raw(stmt("SELECT run FROM pharos_superagent.run_source WHERE tenant=$1 AND channel=$2 AND intent=$3",vec![self.tenant.clone().into(),channel.into(),key.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
                let run:String=prior.try_get("","run").map_err(|_|Error::Unavailable)?;
                return Ok((run.clone(),format!("{run}:user")))
            }
            let run=uuid::Uuid::new_v4().to_string();
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.run(tenant,id,channel,subscription_id,subscription_version,principal,member,agent,model_ref,config_revision,model_config_digest,human_allow_members,human_max_wait_seconds,source_kind,direct_owner,direct_member,direct_consent,status,max_steps,max_tools,budget_ms,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'direct',$14,$15,$16::jsonb,'ready',$17,$18,$19,clock_timestamp()+($19 * interval '1 millisecond'))",vec![self.tenant.clone().into(),run.clone().into(),channel.into(),subscription.into(),version.into(),a.principal.clone().into(),a.membership.clone().into(),agent.clone().into(),model_ref.into(),revision.into(),digest.into(),allow.into(),max_wait.into(),a.principal.clone().into(),a.membership.clone().into(),consent_doc.into(),max_steps.into(),max_tools.into(),budget.into()])).await.map_err(|_|Error::Unavailable)?;
            if let Some(o)=origin { tx.execute_raw(stmt("INSERT INTO pharos_superagent.run_origins(tenant,run,client_kind,client_instance,node_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",vec![self.tenant.clone().into(),run.clone().into(),o.kind.clone().into(),o.instance.clone().into(),o.node.clone().into()])).await.map_err(|_|Error::Unavailable)?; }
                        tx.execute_unprepared("SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;
            let counted=tx.execute_raw(stmt("INSERT INTO pharos_model_keys.usage(tenant_id,month,runs,turns,input_tokens,output_tokens) VALUES($1,(EXTRACT(YEAR FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int*12 + EXTRACT(MONTH FROM (statement_timestamp() AT TIME ZONE 'UTC'))::int - 1),1,0,0,0) ON CONFLICT(tenant_id,month) DO UPDATE SET runs=pharos_model_keys.usage.runs+1",vec![self.tenant.clone().into()])).await;
            match counted { Ok(_)=>{tx.execute_unprepared("RELEASE SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;}, Err(_)=>{tx.execute_unprepared("ROLLBACK TO SAVEPOINT usage_runs").await.map_err(|_|Error::Unavailable)?;} }
tx.execute_raw(stmt("INSERT INTO pharos_superagent.run_source(tenant,channel,run,intent) VALUES($1,$2,$3,$4)",vec![self.tenant.clone().into(),channel.into(),run.clone().into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.inbox(tenant,run,body) VALUES($1,$2,$3)",vec![self.tenant.clone().into(),run.clone().into(),body.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.message(tenant,run,body) VALUES($1,$2,$3)",vec![self.tenant.clone().into(),run.clone().into(),user_message.into()])).await.map_err(|_|Error::Unavailable)?;
            Ok((run.clone(),format!("{run}:user")))
        })
    }
    /// One page of this owner's direct messages. Cursors are run creation
    /// instants in microseconds (positive i64), exclusive like the published
    /// contract; latest pages backwards and default pages forwards.
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_direct_messages(&self,a:&Actor,channel:&str,latest:bool,position:Option<i64>,limit:u32)->Result<super::DirectChatPage> {
        if !(1..=100).contains(&limit){return Err(Error::Invalid)}
        if position.is_some_and(|v|v<=0){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,channel).await?;
            let compare=if latest{"<"}else{">"};
            let order=if latest{"DESC"}else{"ASC"};
            let sql=format!("SELECT r.id,i.body,(extract(epoch from r.created_at)*1000000)::bigint AS cursor,(SELECT t.assistant FROM pharos_superagent.model_turns t WHERE t.tenant=r.tenant AND t.run=r.id AND t.state='applied' AND t.assistant IS NOT NULL ORDER BY t.step DESC LIMIT 1) AS assistant FROM pharos_superagent.run r JOIN pharos_superagent.inbox i ON i.tenant=r.tenant AND i.run=r.id WHERE r.tenant=$1 AND r.channel=$2 AND r.source_kind='direct' AND r.direct_owner=$3 AND r.direct_member=$4 AND ($5::bigint IS NULL OR (extract(epoch from r.created_at)*1000000)::bigint {compare} $5) ORDER BY (extract(epoch from r.created_at)*1000000)::bigint {order},r.id {order} LIMIT $6");
            let rows=tx.query_all_raw(stmt(&sql,vec![self.tenant.clone().into(),channel.into(),a.principal.clone().into(),a.membership.clone().into(),Value::BigInt(position),(limit as i64).into()])).await.map_err(|_|Error::Unavailable)?;
            let full=rows.len()==limit as usize;
            let boundary=rows.last().and_then(|r|r.try_get::<i64>("","cursor").ok());
            let mut messages=Vec::new();
            let ordered:Vec<_>=if latest{rows.iter().rev().collect()}else{rows.iter().collect()};
            for row in ordered{
                let run:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;
                let body:String=row.try_get("","body").map_err(|_|Error::Unavailable)?;
                let assistant:Option<String>=row.try_get("","assistant").map_err(|_|Error::Unavailable)?;
                messages.push(super::DirectChatMessage{id:format!("{run}:user"),run_id:run.clone(),role:"user".into(),body});
                if let Some(raw)=assistant {
                    // model_turns stores the rig envelope; the owner reads the
                    // explicit answer text only, never reasoning or metadata.
                    if let Ok(body)=crate::superagent::rig_adapter::visible_text(&raw) {
                        messages.push(super::DirectChatMessage{id:format!("{run}:assistant"),run_id:run,role:"assistant".into(),body});
                    }
                }
            }
            Ok(super::DirectChatPage{messages,cursor:if full{boundary}else{None}})
        })
    }
    /// Recovery view for an uncertain direct send: the request key maps to the
    /// first committed run, so the client never retries into a second run.
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_direct_request(&self,a:&Actor,channel:&str,request:&str)->Result<Option<super::SuperAgentRunView>> {
        if !superagent_direct_key(request){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,channel).await?;
            let row=tx.query_one_raw(stmt("SELECT r.id,r.status FROM pharos_superagent.source_intent i JOIN pharos_superagent.run_source s ON (s.tenant,s.channel,s.intent)=(i.tenant,i.channel,i.id) JOIN pharos_superagent.run r ON (r.tenant,r.id)=(s.tenant,s.run) WHERE i.tenant=$1 AND i.channel=$2 AND i.id=$3 AND i.actor_principal=$4 AND i.actor_member=$5 AND r.source_kind='direct' AND r.direct_owner=$4 AND r.direct_member=$5",vec![self.tenant.clone().into(),channel.into(),request.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            match row {None=>Ok(None),Some(row)=>{
                let id:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;
                let status:String=row.try_get("","status").map_err(|_|Error::Unavailable)?;
                let status=superagent_status_name(&status).ok_or(Error::Unavailable)?;
                Ok(Some(super::SuperAgentRunView{run_id:id,status:status.into()}))
            }}
        })
    }
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_list(&self,a:&Actor)->Result<Vec<super::SuperAgentBinding>> {
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT s.channel,s.agent FROM pharos_superagent.subscription s JOIN pharos_business.channel_members m ON m.tenant_id=$1 AND m.channel_id=s.channel AND m.principal_id=$2 AND m.membership_id=$3 AND m.active JOIN pharos_business.channels c ON c.tenant_id=$1 AND c.channel_id=s.channel AND NOT c.deleted WHERE s.tenant=$1 AND s.state='active' ORDER BY s.channel,s.agent",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            rows.iter().map(|r|Ok(super::SuperAgentBinding{channel_id:r.try_get("","channel").map_err(|_|Error::Unavailable)?,agent_id:r.try_get("","agent").map_err(|_|Error::Unavailable)?})).collect()
        })
    }
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_single(&self,a:&Actor,channel:&str)->Result<Option<super::SuperAgentBinding>> {
        if !valid(channel){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let row=tx.query_one_raw(stmt("SELECT s.channel,s.agent FROM pharos_superagent.subscription s JOIN pharos_business.channel_members m ON m.tenant_id=$1 AND m.channel_id=s.channel AND m.principal_id=$2 AND m.membership_id=$3 AND m.active JOIN pharos_business.channels c ON c.tenant_id=$1 AND c.channel_id=s.channel AND NOT c.deleted WHERE s.tenant=$1 AND s.channel=$4 AND s.state='active' ORDER BY s.agent LIMIT 1",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            match row {None=>Ok(None),Some(r)=>Ok(Some(super::SuperAgentBinding{channel_id:r.try_get("","channel").map_err(|_|Error::Unavailable)?,agent_id:r.try_get("","agent").map_err(|_|Error::Unavailable)?}))}
        })
    }
    #[cfg(feature = "superagent")]
    pub(super) async fn superagent_run_status(&self,a:&Actor,channel:&str,run:&str)->Result<Option<super::SuperAgentRunView>> {
        if !valid(run){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,channel).await?;
            let row=tx.query_one_raw(stmt("SELECT r.id,r.status FROM pharos_superagent.run r WHERE r.tenant=$1 AND r.channel=$2 AND r.id=$3 AND r.source_kind='direct' AND r.direct_owner=$4 AND r.direct_member=$5",vec![self.tenant.clone().into(),channel.into(),run.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            let Some(row)=row else {return Ok(None)};
            let id:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;
            let status:String=row.try_get("","status").map_err(|_|Error::Unavailable)?;
            let status=superagent_status_name(&status).ok_or(Error::Unavailable)?;
            Ok(Some(super::SuperAgentRunView{run_id:id,status:status.into()}))
        })
    }
    async fn channel(&self,tx:&DatabaseTransaction,actor:&Actor,channel:&str)->Result<()> {
        let rows=tx.query_all_raw(stmt("SELECT c.channel_id FROM pharos_business.channels c JOIN pharos_business.channel_members m USING(tenant_id,channel_id) WHERE c.tenant_id=$1 AND c.channel_id=$2 AND NOT c.deleted AND m.principal_id=$3 AND m.membership_id=$4 AND m.active FOR UPDATE OF c FOR SHARE OF m",vec![self.tenant.clone().into(),channel.into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if rows.len()!=1 {return Err(Error::Denied)} Ok(())
    }
    async fn replay(&self,tx:&DatabaseTransaction,a:&Actor,op:&str,scope:&str,key:&str,fp:&str)->Result<Option<String>> {
        let row=tx.query_one_raw(stmt("SELECT fingerprint,object_id FROM pharos_business.receipts WHERE tenant_id=$1 AND principal_id=$2 AND membership_id=$3 AND operation=$4 AND scope=$5 AND request_key=$6",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),op.into(),scope.into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
        if let Some(row)=row {let old:String=row.try_get("","fingerprint").map_err(|_|Error::Unavailable)?; if old!=fp{return Err(Error::Conflict)} return Ok(Some(row.try_get("","object_id").map_err(|_|Error::Unavailable)?))} Ok(None)
    }
    async fn record(&self,tx:&DatabaseTransaction,a:&Actor,op:&str,scope:&str,key:&str,fp:&str,id:&str)->Result<()> {
        tx.execute_raw(stmt("INSERT INTO pharos_business.receipts(tenant_id,principal_id,membership_id,operation,scope,request_key,fingerprint,object_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),op.into(),scope.into(),key.into(),fp.into(),id.into()])).await.map_err(|_|Error::Unavailable)?; Ok(())
    }
    async fn reserve_event(&self,tx:&DatabaseTransaction,ch:&str)->Result<i64> {
        let row=tx.query_one_raw(stmt("UPDATE pharos_business.channels SET next_event=next_event+1 WHERE tenant_id=$1 AND channel_id=$2 RETURNING next_event",vec![self.tenant.clone().into(),ch.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        row.try_get("","next_event").map_err(|_|Error::Unavailable)
    }
    async fn event_at(&self,tx:&DatabaseTransaction,a:&Actor,ch:&str,cursor:i64,kind:&str,entity:&str)->Result<()> {
        tx.execute_raw(stmt("INSERT INTO pharos_business.outbox(tenant_id,channel_id,cursor,kind,entity_id,origin_principal,origin_membership) VALUES($1,$2,$3,$4,$5,$6,$7)",vec![self.tenant.clone().into(),ch.into(),cursor.into(),kind.into(),entity.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;Ok(())
    }
    async fn event(&self,tx:&DatabaseTransaction,a:&Actor,ch:&str,kind:&str,entity:&str)->Result<()> {
        let cursor=self.reserve_event(tx,ch).await?;self.event_at(tx,a,ch,cursor,kind,entity).await
    }
    pub(super) async fn create_channel(&self,a:&Actor,title:&str,key:&str)->Result<String> {
        let title=title.trim();let key=key.trim();if !valid(title)||!valid(key){return Err(Error::Invalid)}
        with_tx!(self, tx, { self.authorize(tx,a).await?;let fp=fingerprint(&["channel",title]);
        // begin() locks the tenant row exclusively before checking the receipt.
        if let Some(id)=self.replay(tx,a,"channel","",key,&fp).await? {return Ok(id)}
        let id=uuid::Uuid::new_v4().to_string();
        tx.execute_raw(stmt("INSERT INTO pharos_business.channels(tenant_id,channel_id,title) VALUES($1,$2,$3)",vec![self.tenant.clone().into(),id.clone().into(),title.into()])).await.map_err(|_|Error::Unavailable)?;
        tx.execute_raw(stmt("INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,$2,$3,$4,'owner')",vec![self.tenant.clone().into(),id.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        self.record(tx,a,"channel","",key,&fp,&id).await?;self.event(tx,a,&id,"channel_created",&id).await?;Ok(id) })
    }
    pub(super) async fn create_thread(&self,a:&Actor,ch:&str,title:&str,key:&str)->Result<String>{
        with_tx!(self,tx,{ self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;self.create_thread_checked(tx,a,ch,title,key).await })
    }
    pub(super) async fn create_rooted_thread(&self,a:&Actor,ch:&str,title:&str,key:&str,root:&str)->Result<String>{
        let title=title.trim();let key=key.trim();
        if ![ch,title,key,root].iter().all(|x|valid(x)){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            let fp=fingerprint(&["thread",title,root]);
            if let Some(id)=self.replay(tx,a,"thread",ch,key,&fp).await? {return Ok(id)}
            if tx.query_one_raw(stmt("SELECT message_id FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![self.tenant.clone().into(),ch.into(),root.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            if tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND root_message_id=$3",vec![self.tenant.clone().into(),ch.into(),root.into()])).await.map_err(|_|Error::Unavailable)?.is_some(){return Err(Error::Conflict)}
            let id=uuid::Uuid::new_v4().to_string();
            tx.execute_raw(stmt("INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title,root_message_id) VALUES($1,$2,$3,$4,$5)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),title.into(),root.into()])).await.map_err(|_|Error::Unavailable)?;
            self.record(tx,a,"thread",ch,key,&fp,&id).await?;self.event(tx,a,ch,"thread_created",&id).await?;Ok(id)
        })
    }
    // The caller has already checked the current actor and channel in this
    // same transaction; both human and fixed AgentTx paths use this kernel.
    async fn create_thread_checked(&self,tx:&DatabaseTransaction,a:&Actor,ch:&str,title:&str,key:&str)->Result<String>{
        let title=title.trim();let key=key.trim();if ![ch,title,key].iter().all(|x|valid(x)){return Err(Error::Invalid)}
        let fp=fingerprint(&["thread",title]);
        if let Some(id)=self.replay(tx,a,"thread",ch,key,&fp).await?{return Ok(id)}
        let id=uuid::Uuid::new_v4().to_string();tx.execute_raw(stmt("INSERT INTO pharos_business.threads(tenant_id,channel_id,thread_id,title) VALUES($1,$2,$3,$4)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),title.into()])).await.map_err(|_|Error::Unavailable)?;
        self.record(tx,a,"thread",ch,key,&fp,&id).await?;self.event(tx,a,ch,"thread_created",&id).await?;Ok(id)
    }
    pub(super) async fn send(&self,a:&Actor,ch:&str,thread:Option<&str>,body:&str,key:&str)->Result<String>{
        let body=body.trim();let key=key.trim();if !valid(ch)||!valid(key)||body.is_empty()||body.len()>65536||thread.is_some_and(|x|!valid(x)){return Err(Error::Invalid)}
        with_tx!(self, tx, { self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;let scope=thread.unwrap_or("");let receipt_scope=format!("{}:{ch}{scope}",ch.len());let fp=fingerprint(&["send",scope,body]);
        if let Some(id)=self.replay(tx,a,"send",&receipt_scope,key,&fp).await?{return Ok(id)}
        if let Some(t)=thread {let row=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![self.tenant.clone().into(),ch.into(),t.into()])).await.map_err(|_|Error::Unavailable)?;if row.is_none(){return Err(Error::Denied)}}
        let cursor=self.reserve_event(tx,ch).await?;let id=uuid::Uuid::new_v4().to_string();tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,commit_cursor) VALUES($1,$2,$3,$4,$5,$6,$7,'human',$6,$8)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),thread.map(str::to_owned).into(),body.into(),a.principal.clone().into(),a.membership.clone().into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
        self.record(tx,a,"send",&receipt_scope,key,&fp,&id).await?;let entity=thread.map(|t|format!("{t}:{id}")).unwrap_or_else(||id.clone());self.event_at(tx,a,ch,cursor,if thread.is_some(){"message_posted"}else{"channel_message_posted"},&entity).await?;Ok(id) })
    }
    async fn send_local_provenance(&self,a:&Actor,ch:&str,thread:Option<&str>,body:&str,key:&str)->Result<String>{
        let body=body.trim();let key=key.trim();if self.session.is_none()||thread.is_some()||!valid(ch)||!valid(key)||body.is_empty()||body.len()>65536||thread.is_some_and(|x|!valid(x)){return Err(Error::Invalid)}
        with_tx!(self, tx, { self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;let scope=thread.unwrap_or("");let receipt_scope=format!("{}:{ch}{scope}",ch.len());let fp=fingerprint(&["send",scope,body]);
        if let Some(id)=self.replay(tx,a,"send",&receipt_scope,key,&fp).await?{
            let trusted=tx.query_one_raw(stmt("SELECT message FROM pharos_superagent.local_message_provenance WHERE tenant=$1 AND channel=$2 AND message=$3 AND principal=$4 AND member=$5",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if trusted.is_none(){return Err(Error::Conflict)}return Ok(id)
        }
        if let Some(t)=thread {let row=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![self.tenant.clone().into(),ch.into(),t.into()])).await.map_err(|_|Error::Unavailable)?;if row.is_none(){return Err(Error::Denied)}}
        let cursor=self.reserve_event(tx,ch).await?;let id=uuid::Uuid::new_v4().to_string();tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,commit_cursor) VALUES($1,$2,$3,$4,$5,$6,$7,'human',$6,$8)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),thread.map(str::to_owned).into(),body.into(),a.principal.clone().into(),a.membership.clone().into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
        if thread.is_none() {
            if self.session.is_none() { return Err(Error::Denied) }
            tx.execute_raw(stmt("INSERT INTO pharos_superagent.local_message_provenance(tenant,channel,message,principal,member) VALUES($1,$2,$3,$4,$5)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        }
        self.record(tx,a,"send",&receipt_scope,key,&fp,&id).await?;let entity=thread.map(|t|format!("{t}:{id}")).unwrap_or_else(||id.clone());self.event_at(tx,a,ch,cursor,if thread.is_some(){"message_posted"}else{"channel_message_posted"},&entity).await?;Ok(id) })
    }
    /// Create one canonical ready task on an open Thread. Tenant and channel
    /// locks serialize actor-key replay, task creation and commit-order cursor.
    pub(super) async fn create_task(&self,a:&Actor,thread:&str,key:&str,objective:&str,policy:&str)->Result<TaskRow> {
        if !valid(thread)||!valid(key)||objective.trim().is_empty()||objective.len()>16384||!matches!(policy,"required"|"none") {return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 ORDER BY channel_id LIMIT 2",vec![self.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1 {return Err(Error::Denied)}
            let channel:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,&channel).await?;
            let row=tx.query_one_raw(stmt("SELECT status FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR SHARE",vec![self.tenant.clone().into(),channel.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let status:String=row.try_get("","status").map_err(|_|Error::Unavailable)?;
            if status!="open" {return Err(Error::Denied)}
            self.create_task_checked(tx,a,&channel,thread,key,objective,policy).await
        })
    }
    // Channel/member and open thread are locked by the checked caller.
    async fn create_task_checked(&self,tx:&DatabaseTransaction,a:&Actor,channel:&str,thread:&str,key:&str,objective:&str,policy:&str)->Result<TaskRow>{
        self.create_task_checked_scoped(tx,a,channel,thread,key,objective,policy,"").await
    }
    async fn create_task_checked_scoped(&self,tx:&DatabaseTransaction,a:&Actor,channel:&str,thread:&str,key:&str,objective:&str,policy:&str,scope:&str)->Result<TaskRow>{
        if !valid(thread)||!valid(key)||objective.trim().is_empty()||objective.len()>16384||!matches!(policy,"required"|"none") {return Err(Error::Invalid)}
            let fp=fingerprint(&["task",&self.tenant,channel,thread,objective,policy]);
            if let Some(existing)=self.replay(tx,a,"task-operation",scope,key,&fp).await? {
                if existing!=thread {return Err(Error::Conflict)}
                return self.task_row(tx,channel,thread).await;
            }
            let exists=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![self.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if exists.is_some(){return Err(Error::Conflict)}
            let cursor=self.reserve_event(tx,channel).await?;
            tx.execute_raw(stmt("INSERT INTO pharos_business.tasks(tenant_id,channel_id,thread_id,objective,state,revision,result,review_policy,created_cursor) VALUES($1,$2,$3,$4,'ready',1,NULL,$5,$6)",vec![self.tenant.clone().into(),channel.into(),thread.into(),objective.into(),policy.into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
            self.record(tx,a,"task-operation",scope,key,&fp,thread).await?;
            self.event_at(tx,a,channel,cursor,"task_created",&format!("{thread}:1")).await?;
            self.task_row(tx,channel,thread).await
    }
    async fn task_row(&self,tx:&DatabaseTransaction,channel:&str,thread:&str)->Result<TaskRow>{
        let row=tx.query_one_raw(stmt("SELECT thread_id,channel_id,objective,state,revision,result,review_policy FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![self.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        task_row(&row)
    }
    pub(super) async fn task(&self,a:&Actor,thread:&str)->Result<TaskRow> {
        if !valid(thread){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 ORDER BY channel_id LIMIT 2",vec![self.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1 {return Err(Error::Denied)}
            let channel:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,&channel).await?;self.task_row(tx,&channel,thread).await
        })
    }
    pub(super) async fn tasks(&self,a:&Actor,channel:&str)->Result<Vec<TaskRow>> {
        if !valid(channel){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,channel).await?;
            let rows=tx.query_all_raw(stmt("SELECT thread_id,channel_id,objective,state,revision,result,review_policy FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 ORDER BY created_cursor",vec![self.tenant.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
            rows.iter().map(task_row).collect()
        })
    }
    pub(super) async fn tasks_page(&self,a:&Actor,channel:&str,state:Option<&str>,before:Option<&str>,limit:u32)->Result<Vec<TaskRow>> {
        if !valid(channel) || !(1..=100).contains(&limit) { return Err(Error::Invalid) }
        with_tx!(self,tx,{
            self.authorize(tx,a).await?; self.channel(tx,a,channel).await?;
            let cursor:Option<i64> = match before { Some(id) => {
                let row=tx.query_one_raw(stmt("SELECT created_cursor FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3",vec![self.tenant.clone().into(),channel.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Invalid)?;
                Some(row.try_get("","created_cursor").map_err(|_|Error::Unavailable)?)
            }, None => None };
            let rows=tx.query_all_raw(stmt("SELECT thread_id,channel_id,objective,state,revision,result,review_policy FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND ($3::text IS NULL OR state=$3) AND ($4::bigint IS NULL OR created_cursor<$4) ORDER BY created_cursor DESC LIMIT $5",vec![self.tenant.clone().into(),channel.into(),state.map(str::to_owned).into(),cursor.into(),(limit as i64).into()])).await.map_err(|_|Error::Unavailable)?;
            rows.iter().map(task_row).collect()
        })
    }
    pub(super) async fn task_details(&self,a:&Actor,channel:&str,thread:&str)->Result<(Option<String>,Vec<serde_json::Value>,Vec<serde_json::Value>)> {
        with_tx!(self,tx,{
            self.authorize(tx,a).await?; self.channel(tx,a,channel).await?;
            let creator=tx.query_one_raw(stmt("SELECT origin_principal,origin_membership FROM pharos_business.outbox WHERE tenant_id=$1 AND channel_id=$2 AND kind='task_created' AND entity_id=$3 LIMIT 1",vec![self.tenant.clone().into(),channel.into(),format!("{thread}:1").into()])).await.map_err(|_|Error::Unavailable)?;
            let key = |principal:String,membership:String| crate::collaboration::ChatActor { kind:crate::collaboration::ChatActorKind::User,actor_id:principal.clone(),owner_principal_id:principal,membership_instance:membership,session_ref:None }.member_key();
            let author = match creator {Some(r)=>Some(key(r.try_get("","origin_principal").map_err(|_|Error::Unavailable)?,r.try_get("","origin_membership").map_err(|_|Error::Unavailable)?)),None=>None};
            let rows=tx.query_all_raw(stmt("SELECT operation_id,node_id,grant_id,grant_revision,session_ref,project_ref,state,lease_epoch FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 ORDER BY operation_id",vec![self.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            let mut attempts=Vec::new();
            for r in rows { let op:String=r.try_get("","operation_id").map_err(|_|Error::Unavailable)?;
                let actor=tx.query_one_raw(stmt("SELECT principal_id,membership_id FROM pharos_business.receipts WHERE tenant_id=$1 AND operation='task-operation' AND object_id=$2 LIMIT 1",vec![self.tenant.clone().into(),op.clone().into()])).await.map_err(|_|Error::Unavailable)?;
                let dispatcher=match actor {Some(a)=>Some(key(a.try_get("","principal_id").map_err(|_|Error::Unavailable)?,a.try_get("","membership_id").map_err(|_|Error::Unavailable)?)),None=>None};
                attempts.push(serde_json::json!({"operationId":op,"nodeId":r.try_get::<String>("","node_id").map_err(|_|Error::Unavailable)?,"grantId":r.try_get::<String>("","grant_id").map_err(|_|Error::Unavailable)?,"grantRevision":r.try_get::<i64>("","grant_revision").map_err(|_|Error::Unavailable)?,"sessionRef":r.try_get::<String>("","session_ref").map_err(|_|Error::Unavailable)?,"projectRef":r.try_get::<Option<String>>("","project_ref").map_err(|_|Error::Unavailable)?,"state":r.try_get::<String>("","state").map_err(|_|Error::Unavailable)?,"leaseEpoch":r.try_get::<i64>("","lease_epoch").map_err(|_|Error::Unavailable)?,"dispatcher":dispatcher}));
            }
            let rows=tx.query_all_raw(stmt("SELECT revision,result_digest,principal_id,membership_id,approved FROM pharos_business.worker_reviews WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 ORDER BY revision",vec![self.tenant.clone().into(),channel.into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            let mut reviews=Vec::new(); for r in rows { let revision:i64=r.try_get("","revision").map_err(|_|Error::Unavailable)?; reviews.push(serde_json::json!({"id":format!("{thread}:{revision}"),"revision":revision,"resultDigest":r.try_get::<String>("","result_digest").map_err(|_|Error::Unavailable)?,"reviewer":key(r.try_get("","principal_id").map_err(|_|Error::Unavailable)?,r.try_get("","membership_id").map_err(|_|Error::Unavailable)?),"approved":r.try_get::<bool>("","approved").map_err(|_|Error::Unavailable)?})); }
            Ok((author,attempts,reviews))
        })
    }
    /// Resolve a thread in the same transaction as authorization and insertion.
    /// The schema only guarantees (tenant, channel, thread) uniqueness, so an
    /// ambiguous tenant-local thread id fails closed instead of choosing one.
    pub(super) async fn send_thread(&self,a:&Actor,thread:&str,body:&str,key:&str)->Result<ThreadMessageRow> {
        self.send_thread_reply(a,thread,body,key,None).await
    }
    pub(super) async fn send_thread_reply(&self,a:&Actor,thread:&str,body:&str,key:&str,reply:Option<&str>)->Result<ThreadMessageRow> {
        let body=body.trim(); let key=key.trim();
        if !valid(thread)||!valid(key)||body.is_empty()||body.len()>65536 {return Err(Error::Invalid)}
        with_tx!(self, tx, {
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 ORDER BY channel_id LIMIT 2",vec![self.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1 {return Err(Error::Denied)}
            let channel:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,&channel).await?;
            if let Some(reply)=reply {
                if !valid(reply) { return Err(Error::Invalid); }
                let found=tx.query_one_raw(stmt("SELECT 1 FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND message_id=$4",vec![self.tenant.clone().into(),channel.clone().into(),thread.into(),reply.into()])).await.map_err(|_|Error::Unavailable)?;
                if found.is_none() { return Err(Error::Denied); }
            }
            let scope=format!("{}:{channel}{thread}",channel.len()); let fp=if let Some(r)=reply {fingerprint(&["send",thread,body,r])} else {fingerprint(&["send",thread,body])};
            let id=if let Some(id)=self.replay(tx,a,"send",&scope,key,&fp).await? {id} else {
            let cursor=self.reserve_event(tx,&channel).await?;let id=uuid::Uuid::new_v4().to_string();
            tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,commit_cursor,reply_id) VALUES($1,$2,$3,$4,$5,$6,$7,'human',$6,$8,$9)",vec![self.tenant.clone().into(),channel.clone().into(),id.clone().into(),thread.into(),body.into(),a.principal.clone().into(),a.membership.clone().into(),cursor.into(),reply.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?;
            self.record(tx,a,"send",&scope,key,&fp,&id).await?;
            self.event_at(tx,a,&channel,cursor,"message_posted",&format!("{thread}:{id}")).await?;
            id };
            let row=tx.query_one_raw(stmt("SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND message_id=$4",vec![self.tenant.clone().into(),channel.into(),thread.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            thread_message_row(&row)
        })
    }

    pub(super) async fn list_channels(&self,a:&Actor)->Result<Vec<(String,String)>> {
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT c.channel_id,c.title FROM pharos_business.channels c JOIN pharos_business.channel_members m ON m.tenant_id=c.tenant_id AND m.channel_id=c.channel_id WHERE c.tenant_id=$1 AND m.principal_id=$2 AND m.membership_id=$3 AND m.active AND NOT c.deleted ORDER BY c.created_at,c.channel_id COLLATE \"C\" FOR SHARE OF c,m",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            let mut result=Vec::with_capacity(rows.len());for r in rows {result.push((r.try_get("","channel_id").map_err(|_|Error::Unavailable)?,r.try_get("","title").map_err(|_|Error::Unavailable)?));}Ok(result)
        })
    }
    /// Active members whose membership row is still current for this tenant.
    /// Active human members plus active enrolled agents; a stale membership
    /// instance is never projected for either.
    pub(super) async fn list_channel_members(&self,a:&Actor,ch:&str)->Result<Vec<(String,String,String,Option<String>,String,String)>> {
        if !valid(ch){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            self.channel(tx,a,ch).await?;
            let rows=tx.query_all_raw(stmt("SELECT 'user'::text AS kind,m.principal_id,m.membership_id,m.role,u.name,m.principal_id AS actor_id FROM pharos_business.channel_members m JOIN pharos_identity.member i ON i.id=m.membership_id AND i.\"userId\"=m.principal_id AND i.\"organizationId\"=$3 JOIN pharos_identity.\"user\" u ON u.id=m.principal_id WHERE m.tenant_id=$1 AND m.channel_id=$2 AND m.active UNION ALL SELECT 'agent'::text,a.owner_principal,a.owner_membership,cm.role,a.name,a.agent_id AS actor_id FROM pharos_agent_registry.agents a JOIN pharos_agent_registry.channel_memberships cm ON cm.tenant_id=a.tenant_id AND cm.agent_id=a.agent_id WHERE a.tenant_id=$1 AND cm.channel_id=$2 AND cm.active AND NOT a.revoked AND a.expires_at>clock_timestamp() ORDER BY 5, 2",vec![self.tenant.clone().into(),ch.into(),self.org.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            let mut out=Vec::with_capacity(rows.len());
            for r in rows {out.push((r.try_get("","principal_id").map_err(|_|Error::Unavailable)?,r.try_get("","membership_id").map_err(|_|Error::Unavailable)?,r.try_get("","role").map_err(|_|Error::Unavailable)?,r.try_get("","name").ok(),r.try_get("","kind").map_err(|_|Error::Unavailable)?,r.try_get("","actor_id").map_err(|_|Error::Unavailable)?));}
            Ok(out)
        })
    }
    pub(super) async fn list_threads(&self,a:&Actor,ch:&str)->Result<Vec<(String,String,String,Option<String>)>> {
        if !valid(ch){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            let rows=tx.query_all_raw(stmt("SELECT thread_id,title,root_message_id FROM pharos_business.threads WHERE tenant_id=$1 AND channel_id=$2 ORDER BY created_at,thread_id COLLATE \"C\"",vec![self.tenant.clone().into(),ch.into()])).await.map_err(|_|Error::Unavailable)?;
            let mut result=Vec::with_capacity(rows.len());for r in rows {result.push((r.try_get("","thread_id").map_err(|_|Error::Unavailable)?,ch.to_owned(),r.try_get("","title").map_err(|_|Error::Unavailable)?,r.try_get("","root_message_id").map_err(|_|Error::Unavailable)?));}Ok(result)
        })
    }
    pub(super) async fn thread_page(&self, a: &Actor, thread: &str, before: Option<&str>, after: Option<&str>, limit: u32) -> Result<Vec<ThreadMessageRow>> {
        if !valid(thread) || !(1..=100).contains(&limit) || (before.is_some() && after.is_some()) { return Err(Error::Invalid); }
        with_tx!(self, tx, {
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 ORDER BY channel_id LIMIT 2",vec![self.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1 {return Err(Error::Denied)}
            let ch:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,&ch).await?;
            let cursor = if let Some(id) = before.or(after) {
                let rows=tx.query_all_raw(stmt("SELECT commit_cursor FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND message_id=$4",vec![self.tenant.clone().into(),ch.clone().into(),thread.into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
                if rows.len()!=1 {return Err(Error::Invalid)}
                Some(rows[0].try_get::<i64>("","commit_cursor").map_err(|_|Error::Unavailable)?)
            } else {None};
            let reverse=after.is_none();
            let sql=if reverse {"SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND ($4::bigint IS NULL OR commit_cursor<$4) ORDER BY commit_cursor DESC LIMIT $5"} else {"SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND commit_cursor>$4 ORDER BY commit_cursor ASC LIMIT $5"};
            let rows=tx.query_all_raw(stmt(sql,vec![self.tenant.clone().into(),ch.clone().into(),thread.into(),cursor.into(),(limit as i64).into()])).await.map_err(|_|Error::Unavailable)?;
            let mut result=Vec::with_capacity(rows.len());
            for r in rows {result.push(thread_message_row(&r)?);}
            if reverse {result.reverse();}
            Ok(result)
        })
    }
    pub(super) async fn list_thread_messages(&self,a:&Actor,thread:&str)->Result<Vec<ThreadMessageRow>> {
        if !valid(thread){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;
            let rows=tx.query_all_raw(stmt("SELECT channel_id FROM pharos_business.threads WHERE tenant_id=$1 AND thread_id=$2 ORDER BY channel_id LIMIT 2",vec![self.tenant.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1{return Err(Error::Denied)}let ch:String=rows[0].try_get("","channel_id").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,&ch).await?;
            let rows=tx.query_all_raw(stmt("SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 ORDER BY commit_cursor",vec![self.tenant.clone().into(),ch.clone().into(),thread.into()])).await.map_err(|_|Error::Unavailable)?;
            let mut result=Vec::with_capacity(rows.len());for r in rows {result.push(thread_message_row(&r)?);}Ok(result)
        })
    }

}

// Private, transaction-scoped checked dispatch data. Only the two fixed
// authorized entry points construct this after their own live lock checks.
struct CheckedDispatch<'a> { actor:&'a Actor,key:&'a str,fp:&'a str,ch:&'a str,thread:&'a str,node:&'a str,grant:&'a str,expected:i64,grant_revision:i64,session:String,project:Option<String>,operation:Option<String> }
impl CheckedTenant {
    async fn dispatch_checked(&self,tx:&DatabaseTransaction,d:CheckedDispatch<'_>)->Result<String> {
        let CheckedDispatch{actor,key,fp,ch,thread,node,grant,expected,grant_revision,session,project,operation}=d;
        // The grant binds one published directory session. Revalidate that the
        // same node still publishes it before any task mutation, so a stale
        // binding is refused instead of queued for a session that is gone.
        let live=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_directory.sessions WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 FOR SHARE",vec![self.tenant.clone().into(),node.into(),session.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if live.is_none(){return Err(Error::Denied)}
        let changed=tx.execute_raw(stmt("UPDATE pharos_business.tasks SET state='queued',revision=revision+1 WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND state='ready' AND revision=$4",vec![self.tenant.clone().into(),ch.into(),thread.into(),expected.into()])).await.map_err(|_|Error::Unavailable)?;
        if changed.rows_affected()!=1{return Err(Error::Conflict)}
        let op=operation.unwrap_or_else(||uuid::Uuid::new_v4().to_string());
        tx.execute_raw(stmt("INSERT INTO pharos_business.worker_attempts(tenant_id,operation_id,channel_id,thread_id,grant_id,node_id,grant_revision,session_ref,project_ref,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'queued')",vec![self.tenant.clone().into(),op.clone().into(),ch.into(),thread.into(),grant.into(),node.into(),grant_revision.into(),session.into(),project.into()])).await.map_err(|_|Error::Unavailable)?;
        self.record(tx,actor,"task-operation","",key,fp,&op).await?;
        self.event(tx,actor,ch,"task_queued",&format!("{thread}:{}",expected.checked_add(1).ok_or(Error::Unavailable)?)).await?;Ok(op)
    }
}
// STAGING ONLY. The v4 initializer and independently measured catalog/ACL are
// not yet attached. These methods must not be exported until reviewed together.
impl CheckedTenant {
    #[cfg(test)]
    async fn pause_dispatch_for_receipt_test(&self,tx:&DatabaseTransaction,key:&str,thread:&str)->Result<()> {
        let gate={let mut slot=receipt_test_gate().lock().map_err(|_|Error::Unavailable)?;if slot.as_ref().is_some_and(|g|g.key==key && g.tenant==self.tenant && g.thread==thread){slot.take()}else{None}};
        if let Some(gate)=gate {
            let row=tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            let pid:i32=row.try_get("","pid").map_err(|_|Error::Unavailable)?;
            gate.entered.send(pid).map_err(|_|Error::Unavailable)?;
            if !gate.release.await.map_err(|_|Error::Unavailable)? {return Err(Error::Conflict)}
        }
        Ok(())
    }
    pub(super) async fn worker_dispatch(&self,a:&Actor,key:&str,ch:&str,thread:&str,node:&str,grant:&str,expected:i64)->Result<String> {
        if ![key,ch,thread,node,grant].iter().all(|x|valid(x)) || expected<=0 {return Err(Error::Invalid)}
        let revision=expected.to_string();let fp=fingerprint(&["dispatch",&self.tenant,ch,thread,node,grant,&revision]);
        // Recover an already committed operation under current caller/channel
        // authority, independently of whether its execution grant is still live.
        let recovered=with_tx!(self,tx,{self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;self.replay(tx,a,"task-operation","",key,&fp).await})?;
        if let Some(op)=recovered{return Ok(op)}
        with_tx!(self,tx,{
            // Discovery only. This read grants nothing and is checked again
            // after ordered row locks; changed binding causes rollback.
            let discovered=tx.query_one_raw(stmt("SELECT owner_principal,owner_membership FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 AND node_id=$4",vec![self.tenant.clone().into(),ch.into(),grant.into(),node.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let owner=Actor{principal:discovered.try_get("","owner_principal").map_err(|_|Error::Unavailable)?,membership:discovered.try_get("","owner_membership").map_err(|_|Error::Unavailable)?};
            self.lock_discovered_members(tx,Some(a),&[owner.clone()]).await?;
            self.authorize(tx,a).await?;
            // Node enrollment/revocation serializes on this exact guard before
            // credentials; absence is denial rather than a phantom-safe lock.
            let guard=tx.query_one_raw(stmt("SELECT principal FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",vec![self.tenant.clone().into(),owner.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if guard.is_none(){return Err(Error::Denied)}
            let credentials=tx.query_all_raw(stmt("SELECT digest FROM pharos_nodes.credentials WHERE tenant=$1 AND node_id=$2 AND principal=$3 AND membership_id=$4 AND NOT revoked LIMIT 2 FOR SHARE",vec![self.tenant.clone().into(),node.into(),owner.principal.clone().into(),owner.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if credentials.len()!=1{return Err(if credentials.is_empty(){Error::Denied}else{Error::Conflict})}
            let node_digest:Vec<u8>=credentials[0].try_get("","digest").map_err(|_|Error::Unavailable)?;
            self.channel(tx,a,ch).await?;self.channel(tx,&owner,ch).await?;
            let locked=tx.query_one_raw(stmt("SELECT grant_id FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 AND node_id=$4 FOR SHARE",vec![self.tenant.clone().into(),ch.into(),grant.into(),node.into()])).await.map_err(|_|Error::Unavailable)?;
            if locked.is_none(){return Err(Error::Denied)}
            if let Some(op)=self.replay(tx,a,"task-operation","",key,&fp).await? {return Ok(op)}
            let gs=tx.query_all_raw(stmt("SELECT g.revision,g.session_ref,g.project_ref FROM pharos_business.worker_grants g JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_nodes.credentials n ON (n.tenant,n.node_id,n.principal,n.membership_id)=(g.tenant_id,g.node_id,g.owner_principal,g.owner_membership) JOIN pharos_identity.member i ON i.id=g.owner_membership AND i.\"userId\"=g.owner_principal AND i.\"organizationId\"=$5 WHERE g.tenant_id=$1 AND g.channel_id=$2 AND g.grant_id=$3 AND g.node_id=$4 AND g.enabled AND g.expires_at>clock_timestamp() AND m.active AND NOT n.revoked AND g.owner_principal=$6 AND g.owner_membership=$7 AND n.digest=$8",vec![self.tenant.clone().into(),ch.into(),grant.into(),node.into(),self.org.clone().into(),owner.principal.into(),owner.membership.into(),node_digest.into()])).await.map_err(|_|Error::Unavailable)?;
            if gs.len()!=1 {return Err(if gs.is_empty(){Error::Denied}else{Error::Conflict})} let g=&gs[0];
            let grant_revision:i64=g.try_get("","revision").map_err(|_|Error::Unavailable)?;
            let session:String=g.try_get("","session_ref").map_err(|_|Error::Unavailable)?;
            let project:Option<String>=g.try_get("","project_ref").map_err(|_|Error::Unavailable)?;
            let operation=self.dispatch_checked(tx,CheckedDispatch{actor:a,key,fp:&fp,ch,thread,node,grant,expected,grant_revision,session,project,operation:None}).await?;
            #[cfg(test)] self.pause_dispatch_for_receipt_test(tx,key,thread).await?;
            Ok(operation)
        })
    }
    pub(super) async fn worker_review(&self,a:&Actor,ch:&str,thread:&str,revision:i64,digest:&str,approved:bool)->Result<()> {
        if ![ch,thread,digest].iter().all(|x|valid(x)) || revision<=0 {return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            // Review requires an active owner or reviewer, matching the existing SQLite contract.
            let owner=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role IN ('owner','reviewer') FOR SHARE",vec![self.tenant.clone().into(),ch.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if owner.is_none(){return Err(Error::Denied)}
            let old=tx.query_one_raw(stmt("SELECT result_digest,principal_id,membership_id,approved FROM pharos_business.worker_reviews WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND revision=$4",vec![self.tenant.clone().into(),ch.into(),thread.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?;
            if let Some(r)=old {let d:String=r.try_get("","result_digest").map_err(|_|Error::Unavailable)?;let p:String=r.try_get("","principal_id").map_err(|_|Error::Unavailable)?;let m:String=r.try_get("","membership_id").map_err(|_|Error::Unavailable)?;let b:bool=r.try_get("","approved").map_err(|_|Error::Unavailable)?;return if (d.as_str(),p.as_str(),m.as_str(),b)==(digest,a.principal.as_str(),a.membership.as_str(),approved) {Ok(())} else {Err(Error::Conflict)}}
            let row=tx.query_one_raw(stmt("SELECT result FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND revision=$4 AND state='awaiting_review' FOR UPDATE",vec![self.tenant.clone().into(),ch.into(),thread.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let result:Option<String>=row.try_get("","result").map_err(|_|Error::Unavailable)?;let result=result.ok_or(Error::Conflict)?;
            if format!("{:x}",Sha256::digest(result.as_bytes()))!=digest {return Err(Error::Conflict)}
            let state=if approved{"completed"}else{"ready"};
            tx.execute_raw(stmt("UPDATE pharos_business.tasks SET state=$5,revision=revision+1 WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND revision=$4",vec![self.tenant.clone().into(),ch.into(),thread.into(),revision.into(),state.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_business.worker_reviews(tenant_id,channel_id,thread_id,revision,result_digest,principal_id,membership_id,approved) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",vec![self.tenant.clone().into(),ch.into(),thread.into(),revision.into(),digest.into(),a.principal.clone().into(),a.membership.clone().into(),approved.into()])).await.map_err(|_|Error::Unavailable)?;
            self.event(tx,a,ch,"task_reviewed",&format!("{thread}:{}",revision.checked_add(1).ok_or(Error::Unavailable)?)).await?;Ok(())
        })
    }
}

pub(super) struct WorkerScope { tenant: CheckedTenant, proof: crate::nodes::pg_node::PgNodeProof }
#[derive(Debug)]
pub(crate) struct WorkerCommand {pub node_id:String,pub operation_id:String,pub channel_id:String,pub thread_id:String,pub session_ref:String,pub project_ref:Option<String>,pub grant_id:String,pub grant_revision:i64,pub lease_epoch:i64,pub lease_expires:i64,pub objective:String}
impl WorkerScope {
    pub(super) async fn open(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:crate::nodes::pg_node::PgNodeProof)->Result<Self>{
        if !proof.matches(identity) || proof.snapshot().tenant!=tenant.as_str(){return Err(Error::Denied)}
        let checked=CheckedTenant::open(identity,tenant,&proof.snapshot().principal).await?;
        Ok(Self{tenant:checked,proof})
    }
    async fn authorize(&self,tx:&DatabaseTransaction)->Result<Actor>{
        let n=self.proof.snapshot();
        let rows=tx.query_all_raw(stmt("SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![self.tenant.org.clone().into(),n.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if rows.len()!=1{return Err(Error::Denied)}
        let id:String=rows[0].try_get("","id").map_err(|_|Error::Unavailable)?;let role:String=rows[0].try_get("","role").map_err(|_|Error::Unavailable)?;
        if id!=n.membership_id || role.split(',').map(str::trim).any(|x|!matches!(x,"owner"|"admin"|"member")){return Err(Error::Denied)}
        let life=tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![self.tenant.tenant.clone().into(),self.tenant.org.clone().into(),self.tenant.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if life.is_none(){return Err(Error::Denied)}
        let live=self.proof.lock_current(tx).await.map_err(|e|match e {crate::nodes::NodeError::Denied=>Error::Denied,_=>Error::Unavailable})?;
        if (live.tenant,live.principal,live.node_id,live.membership_id)!=(n.tenant.clone(),n.principal.clone(),n.node_id.clone(),n.membership_id.clone()){return Err(Error::Denied)}
        Ok(Actor{principal:n.principal.clone(),membership:n.membership_id.clone()})
    }
    pub(super) async fn claim(&self)->Result<Option<WorkerCommand>> {
        let owner=&self.tenant;with_tx!(owner,tx,{
            let snapshot=self.proof.snapshot();
            let candidate_actor=Actor{principal:snapshot.principal.clone(),membership:snapshot.membership_id.clone()};
            owner.lock_discovered_members(tx,None,&[candidate_actor]).await?;
            let actor=self.authorize(tx).await?;let node=&self.proof.snapshot().node_id;
            // Unlocked discovery cannot authorize or select a stale grant.
            let found=tx.query_one_raw(stmt("SELECT a.operation_id,a.channel_id,a.thread_id,a.grant_id FROM pharos_business.worker_attempts a JOIN pharos_business.worker_grants g USING(tenant_id,channel_id,grant_id) JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_business.tasks t ON t.tenant_id=a.tenant_id AND t.channel_id=a.channel_id AND t.thread_id=a.thread_id JOIN pharos_business.channels c ON c.tenant_id=a.tenant_id AND c.channel_id=a.channel_id WHERE a.tenant_id=$1 AND a.node_id=$2 AND g.node_id=a.node_id AND g.owner_principal=$3 AND g.owner_membership=$4 AND g.enabled AND g.expires_at>clock_timestamp() AND g.revision=a.grant_revision AND m.active AND NOT c.deleted AND t.state='queued' AND (a.state='queued' OR (a.state='leased' AND a.lease_expires<clock_timestamp())) ORDER BY a.operation_id LIMIT 1",vec![owner.tenant.clone().into(),node.clone().into(),actor.principal.clone().into(),actor.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            let Some(found)=found else{return Ok(None)};
            let op:String=found.try_get("","operation_id").map_err(|_|Error::Unavailable)?;let ch:String=found.try_get("","channel_id").map_err(|_|Error::Unavailable)?;let thread:String=found.try_get("","thread_id").map_err(|_|Error::Unavailable)?;let grant:String=found.try_get("","grant_id").map_err(|_|Error::Unavailable)?;
            owner.channel(tx,&actor,&ch).await?;
            let g=tx.query_one_raw(stmt("SELECT grant_id FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 FOR SHARE",vec![owner.tenant.clone().into(),ch.clone().into(),grant.clone().into()])).await.map_err(|_|Error::Unavailable)?;if g.is_none(){return Err(Error::Denied)}
            let t=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR UPDATE",vec![owner.tenant.clone().into(),ch.clone().into(),thread.clone().into()])).await.map_err(|_|Error::Unavailable)?;if t.is_none(){return Err(Error::Denied)}
            let a=tx.query_one_raw(stmt("SELECT operation_id FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND operation_id=$2 FOR UPDATE",vec![owner.tenant.clone().into(),op.clone().into()])).await.map_err(|_|Error::Unavailable)?;if a.is_none(){return Err(Error::Denied)}
            // All bindings and predicates are re-read after their row locks.
            let r=tx.query_one_raw(stmt("SELECT a.session_ref,a.project_ref,a.grant_revision,t.objective FROM pharos_business.worker_attempts a JOIN pharos_business.worker_grants g USING(tenant_id,channel_id,grant_id) JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_business.tasks t ON t.tenant_id=a.tenant_id AND t.channel_id=a.channel_id AND t.thread_id=a.thread_id WHERE a.tenant_id=$1 AND a.operation_id=$2 AND a.node_id=$3 AND a.channel_id=$4 AND a.thread_id=$5 AND a.grant_id=$6 AND g.node_id=$3 AND g.owner_principal=$7 AND g.owner_membership=$8 AND g.enabled AND g.expires_at>clock_timestamp() AND g.revision=a.grant_revision AND m.active AND t.state='queued' AND (a.state='queued' OR (a.state='leased' AND a.lease_expires<clock_timestamp()))",vec![owner.tenant.clone().into(),op.clone().into(),node.clone().into(),ch.clone().into(),thread.clone().into(),grant.clone().into(),actor.principal.into(),actor.membership.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let update=tx.query_one_raw(stmt("UPDATE pharos_business.worker_attempts SET state='leased',lease_epoch=lease_epoch+1,lease_expires=clock_timestamp()+interval '60 seconds' WHERE tenant_id=$1 AND operation_id=$2 RETURNING lease_epoch, floor(extract(epoch FROM lease_expires))::bigint AS lease_expires",vec![owner.tenant.clone().into(),op.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            Ok(Some(WorkerCommand{node_id:self.proof.snapshot().node_id.clone(),operation_id:op,channel_id:ch,thread_id:thread,session_ref:r.try_get("","session_ref").map_err(|_|Error::Unavailable)?,project_ref:r.try_get("","project_ref").map_err(|_|Error::Unavailable)?,grant_id:grant,grant_revision:r.try_get("","grant_revision").map_err(|_|Error::Unavailable)?,lease_epoch:update.try_get("","lease_epoch").map_err(|_|Error::Unavailable)?,lease_expires:update.try_get("","lease_expires").map_err(|_|Error::Unavailable)?,objective:r.try_get("","objective").map_err(|_|Error::Unavailable)?}))
        })
    }
}
impl WorkerScope {
    /// The caller must persist and reconcile an unknown commit before any external retry.
    pub(super) async fn receipt(&self,op:&str,epoch:i64,kind:&str,result:Option<&str>)->Result<i64> {
        if !valid(op)||epoch<=0||!matches!(kind,"started"|"completed"|"failed"|"uncertain") || result.is_some_and(|r|r.len()>16384) || (kind=="started"&&result.is_some()) || (matches!(kind,"completed"|"failed")&&result.is_none()){return Err(Error::Invalid)}
        let owner=&self.tenant;with_tx!(owner,tx,{
            let snapshot=self.proof.snapshot();let candidate=Actor{principal:snapshot.principal.clone(),membership:snapshot.membership_id.clone()};
            owner.lock_discovered_members(tx,None,&[candidate]).await?;
            let actor=self.authorize(tx).await?;let node=&self.proof.snapshot().node_id;
            let discovered=tx.query_one_raw(stmt("SELECT channel_id,thread_id,grant_id FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND operation_id=$2 AND node_id=$3",vec![owner.tenant.clone().into(),op.into(),node.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let channel:String=discovered.try_get("","channel_id").map_err(|_|Error::Unavailable)?;let thread:String=discovered.try_get("","thread_id").map_err(|_|Error::Unavailable)?;let grant:String=discovered.try_get("","grant_id").map_err(|_|Error::Unavailable)?;
            owner.channel(tx,&actor,&channel).await?;
            if tx.query_one_raw(stmt("SELECT grant_id FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 FOR SHARE",vec![owner.tenant.clone().into(),channel.clone().into(),grant.clone().into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            if tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR UPDATE",vec![owner.tenant.clone().into(),channel.clone().into(),thread.clone().into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            if tx.query_one_raw(stmt("SELECT operation_id FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND operation_id=$2 FOR UPDATE",vec![owner.tenant.clone().into(),op.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            let row=tx.query_one_raw(stmt("SELECT a.channel_id,a.thread_id,a.state,a.lease_epoch,a.result,t.review_policy,floor(extract(epoch FROM a.lease_expires))::bigint AS lease_expiry,(a.lease_expires>clock_timestamp()) AS live FROM pharos_business.worker_attempts a JOIN pharos_business.worker_grants g USING(tenant_id,channel_id,grant_id) JOIN pharos_business.channel_members m ON (m.tenant_id,m.channel_id,m.principal_id,m.membership_id)=(g.tenant_id,g.channel_id,g.owner_principal,g.owner_membership) JOIN pharos_business.tasks t ON t.tenant_id=a.tenant_id AND t.channel_id=a.channel_id AND t.thread_id=a.thread_id WHERE a.tenant_id=$1 AND a.operation_id=$2 AND a.node_id=$3 AND g.owner_principal=$4 AND g.owner_membership=$5 AND g.enabled AND g.expires_at>clock_timestamp() AND g.revision=a.grant_revision AND m.active AND a.channel_id=$6 AND a.thread_id=$7 AND a.grant_id=$8",vec![owner.tenant.clone().into(),op.into(),node.clone().into(),actor.principal.clone().into(),actor.membership.clone().into(),channel.into(),thread.into(),grant.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let old_epoch:i64=row.try_get("","lease_epoch").map_err(|_|Error::Unavailable)?;let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let old:Option<String>=row.try_get("","result").map_err(|_|Error::Unavailable)?;let live:bool=row.try_get("","live").map_err(|_|Error::Unavailable)?;let expiry:i64=row.try_get("","lease_expiry").map_err(|_|Error::Unavailable)?;
            if old_epoch!=epoch{return Err(Error::Conflict)}
            if state==kind && old.as_deref()==result {return if kind=="started" && !live {Err(Error::Conflict)}else{Ok(expiry)}}
            let terminal_after_start=matches!(kind,"completed"|"failed") && (state=="started" || (state=="uncertain" && matches!(old.as_deref(),None|Some("outcome_unknown"))));
            if !(live || (state=="started" && kind=="uncertain") || terminal_after_start) || !((state=="leased"&&kind=="started")||terminal_after_start||(state=="started"&&kind=="uncertain")){return Err(Error::Conflict)}
            let ch:String=row.try_get("","channel_id").map_err(|_|Error::Unavailable)?;let th:String=row.try_get("","thread_id").map_err(|_|Error::Unavailable)?;let policy:String=row.try_get("","review_policy").map_err(|_|Error::Unavailable)?;
            let target=match kind {"started"=>"running","completed" if policy=="required"=>"awaiting_review","completed"=>"completed","failed"=>"failed",_=>"uncertain"};
            let updated_attempt=tx.query_one_raw(stmt("UPDATE pharos_business.worker_attempts SET state=$3,result=$4,lease_expires=CASE WHEN $3='started' THEN clock_timestamp()+interval '600 seconds' ELSE lease_expires END WHERE tenant_id=$1 AND operation_id=$2 RETURNING floor(extract(epoch FROM lease_expires))::bigint AS lease_expiry",vec![owner.tenant.clone().into(),op.into(),kind.into(),result.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
            let updated_expiry:i64=updated_attempt.try_get("","lease_expiry").map_err(|_|Error::Unavailable)?;
            let updated=tx.query_one_raw(stmt("UPDATE pharos_business.tasks SET state=$4,result=$5,revision=revision+1 WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND state=$6 RETURNING revision",vec![owner.tenant.clone().into(),ch.clone().into(),th.clone().into(),target.into(),result.map(str::to_owned).into(),(if kind=="started"{"queued"}else if state=="uncertain"{"uncertain"}else{"running"}).into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let revision:i64=updated.try_get("","revision").map_err(|_|Error::Unavailable)?;
            owner.event(tx,&actor,&ch,"task_state",&format!("{th}:{revision}")).await?;Ok(updated_expiry)
        })
    }
}
impl CheckedTenant {
    /// The session reference must already have been explicitly shared by this
    /// owner; this method does not derive authority from directory metadata.
    pub(super) async fn worker_grant(&self,a:&Actor,key:&str,ch:&str,node:&str,session:&str,project:Option<&str>,expires_unix:i64)->Result<String>{
        let _=(a,key,ch,node,session,project,expires_unix);
        Err(Error::MissingCapability)
    }
}
impl CheckedTenant {
    /// An active channel owner can conservatively recover an expired started
    /// attempt after Node/grant revocation. This never resends an effect and
    /// never invents a successful result; external reconciliation is separate.
    pub(super) async fn recover_expired_worker(&self,a:&Actor,ch:&str,op:&str,epoch:i64,expected_revision:i64)->Result<()> {
        if !valid(ch)||!valid(op)||epoch<=0||expected_revision<=0{return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            let member=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![self.tenant.clone().into(),ch.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if member.is_none(){return Err(Error::Denied)}
            let found=tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND channel_id=$2 AND operation_id=$3",vec![self.tenant.clone().into(),ch.into(),op.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
            let discovered_thread:String=found.try_get("","thread_id").map_err(|_|Error::Unavailable)?;
            if tx.query_one_raw(stmt("SELECT thread_id FROM pharos_business.tasks WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 FOR UPDATE",vec![self.tenant.clone().into(),ch.into(),discovered_thread.clone().into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            if tx.query_one_raw(stmt("SELECT operation_id FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND operation_id=$2 FOR UPDATE",vec![self.tenant.clone().into(),op.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}
            let row=tx.query_one_raw(stmt("SELECT a.thread_id,a.state,a.lease_epoch,t.revision,(a.lease_expires<clock_timestamp()) AS expired FROM pharos_business.worker_attempts a JOIN pharos_business.tasks t USING(tenant_id,channel_id,thread_id) WHERE a.tenant_id=$1 AND a.channel_id=$2 AND a.operation_id=$3 AND a.thread_id=$4",vec![self.tenant.clone().into(),ch.into(),op.into(),discovered_thread.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Conflict)?;
            let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;let current_epoch:i64=row.try_get("","lease_epoch").map_err(|_|Error::Unavailable)?;let current_revision:i64=row.try_get("","revision").map_err(|_|Error::Unavailable)?;
            if current_epoch!=epoch{return Err(Error::Conflict)}
            if state=="uncertain" {return if expected_revision.checked_add(1)==Some(current_revision){Ok(())}else{Err(Error::Conflict)}}
            if current_revision!=expected_revision{return Err(Error::Conflict)}
            let expired:Option<bool>=row.try_get("","expired").map_err(|_|Error::Unavailable)?;if state!="started" || expired!=Some(true){return Err(Error::Conflict)}
            let thread:String=row.try_get("","thread_id").map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("UPDATE pharos_business.worker_attempts SET state='uncertain' WHERE tenant_id=$1 AND operation_id=$2 AND state='started'",vec![self.tenant.clone().into(),op.into()])).await.map_err(|_|Error::Unavailable)?;
            let changed=tx.execute_raw(stmt("UPDATE pharos_business.tasks SET state='uncertain',revision=revision+1 WHERE tenant_id=$1 AND channel_id=$2 AND thread_id=$3 AND state='running'",vec![self.tenant.clone().into(),ch.into(),thread.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if changed.rows_affected()!=1{return Err(Error::Conflict)}
            self.event(tx,a,ch,"task_uncertain",&thread).await?;Ok(())
        })
    }
}

/// Lock human session first, then every discovered membership in deterministic
/// membership-ID order. A discovery is never itself authority: each row is
/// re-read under lock, must be unique in this organization and must retain the
/// exact discovered principal and instance. Caller must lock subsequent tenant,
/// credential, channel, grant, task and attempt in the documented order and
/// revalidate every predicate before writing.
impl CheckedTenant {
    pub(super) async fn lock_discovered_members(&self,tx:&DatabaseTransaction,session_actor:Option<&Actor>,discovered:&[Actor])->Result<()> {
        if let Some(actor)=session_actor {
            let session=self.session.as_deref().ok_or(Error::Denied)?;
            let row=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![session.into(),actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if row.is_none(){return Err(Error::Denied)}
        }
        let mut ordered:Vec<&Actor>=discovered.iter().collect();
        if let Some(actor)=session_actor {ordered.push(actor)}
        ordered.sort_by(|a,b|(&a.membership,&a.principal).cmp(&(&b.membership,&b.principal)));
        ordered.dedup_by(|a,b|a.membership==b.membership && a.principal==b.principal);
        if ordered.iter().any(|a|!valid(&a.membership)||!valid(&a.principal)){return Err(Error::Invalid)}
        for actor in ordered {
            let rows=tx.query_all_raw(stmt("SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![self.org.clone().into(),actor.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if rows.len()!=1{return Err(Error::Denied)}
            let id:String=rows[0].try_get("","id").map_err(|_|Error::Unavailable)?;
            let role:String=rows[0].try_get("","role").map_err(|_|Error::Unavailable)?;
            if id!=actor.membership || role.split(',').map(str::trim).any(|r|!matches!(r,"owner"|"admin"|"member")){return Err(Error::Denied)}
        }
        Ok(())
    }
}
impl WorkerScope {
    /// Only a Node-authenticated explicit publication grants this session;
    /// directory metadata and human-provided session refs cannot mint grants.
    pub(super) async fn publish_grant(&self,ch:&str,id:&str,session:&str,project:Option<&str>,expires_unix:i64,revision:i64,enabled:bool)->Result<()> {
        if ![ch,id,session].iter().all(|s|valid(s)) || project.is_some_and(|s|!valid(s)) || expires_unix<=0 || revision<=0 {return Err(Error::Invalid)}
        let owner=&self.tenant;with_tx!(owner,tx,{
            let n=self.proof.snapshot();let candidate=Actor{principal:n.principal.clone(),membership:n.membership_id.clone()};
            owner.lock_discovered_members(tx,None,&[candidate]).await?;
            let actor=self.authorize(tx).await?;owner.channel(tx,&actor,ch).await?;
            let prior=tx.query_one_raw(stmt("SELECT node_id,owner_principal,owner_membership,session_ref,project_ref,floor(extract(epoch FROM expires_at))::bigint AS expiry,revision,enabled FROM pharos_business.worker_grants WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 FOR UPDATE",vec![owner.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
            if let Some(row)=prior {
                let node:String=row.try_get("","node_id").map_err(|_|Error::Unavailable)?;let principal:String=row.try_get("","owner_principal").map_err(|_|Error::Unavailable)?;let membership:String=row.try_get("","owner_membership").map_err(|_|Error::Unavailable)?;
                let old_session:String=row.try_get("","session_ref").map_err(|_|Error::Unavailable)?;let old_project:Option<String>=row.try_get("","project_ref").map_err(|_|Error::Unavailable)?;let old_expiry:i64=row.try_get("","expiry").map_err(|_|Error::Unavailable)?;let old_revision:i64=row.try_get("","revision").map_err(|_|Error::Unavailable)?;let old_enabled:bool=row.try_get("","enabled").map_err(|_|Error::Unavailable)?;
                if node!=n.node_id||principal!=actor.principal||membership!=actor.membership||revision<old_revision{return Err(Error::Conflict)}
                if revision==old_revision{return if (old_session.as_str(),old_project.as_deref(),old_expiry,old_enabled)==(session,project,expires_unix,enabled){Ok(())}else{Err(Error::Conflict)}}
                let changed=tx.execute_raw(stmt("UPDATE pharos_business.worker_grants SET session_ref=$4,project_ref=$5,expires_at=to_timestamp($6),revision=$7,enabled=$8 WHERE tenant_id=$1 AND channel_id=$2 AND grant_id=$3 AND (NOT $8 OR to_timestamp($6)>clock_timestamp())",vec![owner.tenant.clone().into(),ch.into(),id.into(),session.into(),project.map(str::to_owned).into(),expires_unix.into(),revision.into(),enabled.into()])).await.map_err(|_|Error::Unavailable)?;
                if changed.rows_affected()!=1{return Err(Error::Invalid)}
            } else {
                let created=tx.execute_raw(stmt("INSERT INTO pharos_business.worker_grants(tenant_id,channel_id,grant_id,node_id,owner_principal,owner_membership,session_ref,project_ref,expires_at,revision,enabled) SELECT $1,$2,$3,$4,$5,$6,$7,$8,to_timestamp($9),$10,$11 WHERE NOT $11 OR to_timestamp($9)>clock_timestamp()",vec![owner.tenant.clone().into(),ch.into(),id.into(),n.node_id.clone().into(),actor.principal.clone().into(),actor.membership.clone().into(),session.into(),project.map(str::to_owned).into(),expires_unix.into(),revision.into(),enabled.into()])).await.map_err(|_|Error::Unavailable)?;
                if created.rows_affected()!=1{return Err(Error::Invalid)}
            }
            owner.event(tx,&actor,ch,"worker_grant_published",id).await?;Ok(())
        })
    }
}

fn valid_agent_token(token:&str)->bool {
    token.len()==69 && token.starts_with("pha1_") && token.as_bytes()[5..].iter().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase())
}
#[cfg(test)]
mod pg_agent_token_tests {
    #[test]
    fn token_format_rejects_wrong_prefix_length_uppercase_and_unicode() {
        assert!(super::valid_agent_token(&format!("pha1_{}","ab".repeat(32))));
        assert!(!super::valid_agent_token(&format!("pha1_{}","AB".repeat(32))));
        assert!(!super::valid_agent_token("pha1_123"));
        assert!(!super::valid_agent_token(&format!("phn1_{}","ab".repeat(32))));
        assert!(!super::valid_agent_token(&format!("pha1_{}é","ab".repeat(31))));
    }
}
pub(super) struct PgAgentProof {
    binding: std::sync::Arc<()>, digest: Vec<u8>, tenant: String, principal: String,
    member: String, agent: String, channel: String, model: String, revision: i64,
}
pub(super) struct PgAgentAuthority { tenant: CheckedTenant, binding: std::sync::Arc<()> }
impl PgAgentProof {
    pub(super) fn binding(&self) -> (&str, &str, i64) { (&self.channel, &self.model, self.revision) }
    pub(super) fn matches_host(&self, tenant:&str, channel:&str, principal:&str, member:&str, agent:&str, model:&str) -> bool { (self.tenant.as_str(),self.channel.as_str(),self.principal.as_str(),self.member.as_str(),self.agent.as_str(),self.model.as_str()) == (tenant,channel,principal,member,agent,model) }
}
/// This transaction can only be created by its authority's checked pool. No raw
/// caller-provided DatabaseTransaction is accepted as same-pool evidence.
pub(super) struct PgAgentTx<'a> { authority: &'a PgAgentAuthority, tx: DatabaseTransaction, authorized:bool, validated:bool, source_tx:std::sync::Arc<()> }
pub(super) struct PgAgentScope { tenant:String, principal:String, member:String, agent:String, channel:String, model:String, revision:i64 }
// Do not publish this authority until the v5 catalog/role/ACL and initializer
// are measured and accepted; this is an explicit release gate.
fn agent_catalog_measured_gate()->Result<()> {if super::measured_pg::agent(){Ok(())}else{Err(Error::MissingCapability)}}
pub(super) async fn validate_agents_namespace(identity:&crate::identity::PgIdentityStore)->Result<()> {
    let id=crate::control::initializer::checked_identity(identity).await.map_err(|_|Error::Unavailable)?;
    let db=identity.database();super::agent_catalog::validate(&db,&id.1,&id.2).await?;
    let rows=db.query_all_raw(stmt("SELECT format_version,identity_nonce::text AS nonce,identity_database,owner_role,app_role FROM pharos_agents.manifest",vec![])).await.map_err(|_|Error::Unavailable)?;
    if rows.len()!=1{return Err(Error::Unavailable)}let row=&rows[0];
    let version:i32=row.try_get("","format_version").map_err(|_|Error::Unavailable)?;
    let nonce:String=row.try_get("","nonce").map_err(|_|Error::Unavailable)?;
    let database:String=row.try_get("","identity_database").map_err(|_|Error::Unavailable)?;
    let owner:String=row.try_get("","owner_role").map_err(|_|Error::Unavailable)?;
    let app:String=row.try_get("","app_role").map_err(|_|Error::Unavailable)?;
    if version!=2||(database,owner,app,nonce)!=id{return Err(Error::Unavailable)}Ok(())
}
impl PgAgentAuthority {
    /// Fixture-only gate bypass; human session is still real same-pool proof.
    #[cfg(any(test, feature="superagent-test"))]
    pub(super) async fn fixture_owner(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession)->Result<Self> {
        if !proof.matches(identity){return Err(Error::Denied)}
        let mut checked=CheckedTenant::open(identity,tenant,proof.principal()).await?;checked.require_session(proof.session_id());
        Ok(Self{tenant:checked,binding:identity.identity_binding()})
    }
}
impl PgAgentAuthority {
    /// This authority can carry a session only when open_owner was constructed
    /// from the same-pool opaque framework proof; the transaction rechecks it.
    pub(super) async fn send_authenticated_main(&self,actor:&Actor,channel:&str,body:&str,key:&str)->Result<String> {
        if self.tenant.session.is_none(){return Err(Error::Denied)}
        self.tenant.send_local_provenance(actor,channel,None,body,key).await
    }
}
impl PgAgentAuthority {
    /// The human owner proof is issued by the framework over this exact pool.
    /// The fixed v5 catalog is independently validated before capability minting.
    pub(super) async fn open_owner(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,proof:&crate::identity::PgAuthenticatedSession)->Result<Self> {
        if !proof.matches(identity){return Err(Error::Denied)}
        agent_catalog_measured_gate()?;
        validate_namespace(identity).await?;validate_agents_namespace(identity).await?;
        let mut checked=CheckedTenant::open(identity,tenant,proof.principal()).await?;
        checked.require_session(proof.session_id());
        Ok(Self{tenant:checked,binding:identity.identity_binding()})
    }
    /// Discover the claimed principal only as input to checked mapping; the
    /// token and exact binding are independently revalidated under effect locks.
    pub(super) async fn open_agent(identity:&crate::identity::PgIdentityStore,tenant:&crate::TenantId,token:&str,channel:&str)->Result<(Self,PgAgentProof)> {
        if !valid_agent_token(token)||!valid(channel){return Err(Error::Denied)}
        agent_catalog_measured_gate()?;
        validate_namespace(identity).await?;validate_agents_namespace(identity).await?;
        let digest=Sha256::digest(token.as_bytes()).to_vec();
        let row=identity.database().query_one_raw(stmt("SELECT principal_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND digest=$2 AND NOT revoked AND expires_at>clock_timestamp()",vec![tenant.as_str().into(),digest.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
        let principal:String=row.try_get("","principal_id").map_err(|_|Error::Unavailable)?;
        let checked=CheckedTenant::open(identity,tenant,&principal).await?;
        let authority=Self{tenant:checked,binding:identity.identity_binding()};
        let proof=authority.authenticate(token,channel).await?;Ok((authority,proof))
    }
    /// This mints only same-pool authentication evidence, not admission authority.
    pub(super) async fn authenticate(&self,token:&str,channel:&str)->Result<PgAgentProof> {
        if !valid_agent_token(token) || !valid(channel){return Err(Error::Denied)}
        let digest=Sha256::digest(token.as_bytes()).to_vec();
        let rows=self.tenant.db.query_all_raw(stmt("SELECT c.tenant_id,c.principal_id,c.membership_id,c.agent_id,b.model_ref,b.config_revision FROM pharos_agents.credentials c JOIN pharos_agents.bindings b USING(tenant_id,agent_id) WHERE c.tenant_id=$1 AND c.digest=$2 AND NOT c.revoked AND c.expires_at>clock_timestamp() AND b.channel_id=$3 AND b.active LIMIT 2",vec![self.tenant.tenant.clone().into(),digest.clone().into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
        if rows.len()!=1{return Err(Error::Denied)} let r=&rows[0];
        Ok(PgAgentProof{binding:self.binding.clone(),digest,tenant:r.try_get("","tenant_id").map_err(|_|Error::Unavailable)?,principal:r.try_get("","principal_id").map_err(|_|Error::Unavailable)?,member:r.try_get("","membership_id").map_err(|_|Error::Unavailable)?,agent:r.try_get("","agent_id").map_err(|_|Error::Unavailable)?,channel:channel.into(),model:r.try_get("","model_ref").map_err(|_|Error::Unavailable)?,revision:r.try_get("","config_revision").map_err(|_|Error::Unavailable)?})
    }
    pub(super) async fn begin<'a>(&'a self,proof:&PgAgentProof)->Result<PgAgentTx<'a>> {
        if !std::sync::Arc::ptr_eq(&self.binding,&proof.binding)||proof.tenant!=self.tenant.tenant{return Err(Error::Denied)}
        let tx=tokio::time::timeout(std::time::Duration::from_secs(10),self.tenant.db.begin()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)?;
        Ok(PgAgentTx{authority:self,tx,authorized:false,validated:false,source_tx:std::sync::Arc::new(())})
    }
}
impl PgAgentTx<'_> {
    /// Exact Agent scope is checked and locked in the transaction that must
    /// contain the fixed coordinator mutation. This returns no pool or callback.
    pub(super) async fn authorize(&mut self,proof:&PgAgentProof,channel:&str,model:&str,revision:i64)->Result<PgAgentScope> {
        if self.authorized{return Err(Error::Conflict)} self.authorized=true;
        let owner=&self.authority.tenant;
        if !std::sync::Arc::ptr_eq(&self.authority.binding,&proof.binding)||proof.tenant!=owner.tenant||proof.channel!=channel||proof.model!=model||proof.revision!=revision{return Err(Error::Denied)}
        let actor=Actor{principal:proof.principal.clone(),membership:proof.member.clone()};
        owner.lock_discovered_members(&self.tx,None,&[actor.clone()]).await?;
        let life=self.tx.query_one_raw(stmt("SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON m.tenant_id=t.tenant_id AND m.organization_id=t.organization_id WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.identity_nonce=$3 AND t.state='ready' FOR UPDATE OF t",vec![owner.tenant.clone().into(),owner.org.clone().into(),owner.nonce.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if life.is_none(){return Err(Error::Denied)}
        let credential=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND principal_id=$3 AND membership_id=$4 AND digest=$5 AND NOT revoked AND expires_at>clock_timestamp() FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),proof.principal.clone().into(),proof.member.clone().into(),proof.digest.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if credential.is_none(){return Err(Error::Denied)}
        owner.channel(&self.tx,&actor,channel).await?;
        let binding=self.tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.bindings WHERE tenant_id=$1 AND agent_id=$2 AND channel_id=$3 AND model_ref=$4 AND config_revision=$5 AND active FOR SHARE",vec![proof.tenant.clone().into(),proof.agent.clone().into(),channel.into(),model.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?;
        if binding.is_none(){return Err(Error::Denied)}
        self.validated=true;
        Ok(PgAgentScope{tenant:proof.tenant.clone(),principal:proof.principal.clone(),member:proof.member.clone(),agent:proof.agent.clone(),channel:channel.into(),model:model.into(),revision})
    }
    // The future coordinator adapter must add closed fixed mutations here and
    // keep this transaction alive through commit/rollback and cancellation.
    pub(super) async fn commit(self)->Result<()> {
        if !self.validated {return Err(Error::Denied)}
        tokio::time::timeout(std::time::Duration::from_secs(15),self.tx.commit()).await.map_err(|_|Error::UnknownCommit)?.map_err(|_|Error::UnknownCommit)
    }
    pub(super) async fn rollback(self)->Result<()> {tokio::time::timeout(std::time::Duration::from_secs(5),self.tx.rollback()).await.map_err(|_|Error::Unavailable)?.map_err(|_|Error::Unavailable)}
}
impl PgAgentAuthority {
    /// Owner session required; the token is returned once only after commit.
    /// UnknownCommit is deliberately not reported as absence or retried.
    pub(super) async fn register(&self,a:&Actor,channel:&str,model:&str,revision:i64,ttl_seconds:i64)->Result<(String,String)> {
        use rand::RngCore;
        let mut random=[0u8;32];rand::rngs::OsRng.fill_bytes(&mut random);
        let token=format!("pha1_{}",hex::encode(random));
        self.register_inner(a,channel,model,revision,ttl_seconds,token).await
    }
    /// Feature-only deterministic synthetic input enables nonvacuous TRACE
    /// controls while using exactly the production registration transaction.
    #[cfg(any(test, feature="superagent-test"))]
    pub(super) async fn register_synthetic(&self,a:&Actor,channel:&str,model:&str,revision:i64,ttl_seconds:i64,token:String)->Result<(String,String)> {
        self.register_inner(a,channel,model,revision,ttl_seconds,token).await
    }
    async fn register_inner(&self,a:&Actor,channel:&str,model:&str,revision:i64,ttl_seconds:i64,token:String)->Result<(String,String)> {
        if !valid(channel)||!valid(model)||!valid_agent_token(&token)||revision<=0||!(1..=31_536_000).contains(&ttl_seconds)||self.tenant.session.is_none(){return Err(Error::Invalid)}
        let digest=Sha256::digest(token.as_bytes()).to_vec();let id=uuid::Uuid::new_v4().to_string();
        let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,a).await?;owner.channel(tx,a,channel).await?;
            let channel_owner=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if channel_owner.is_none(){return Err(Error::Denied)}
            tx.execute_raw(stmt("INSERT INTO pharos_agents.credentials(tenant_id,agent_id,principal_id,membership_id,digest,expires_at) VALUES($1,$2,$3,$4,$5,clock_timestamp()+($6::bigint * interval '1 second'))",vec![owner.tenant.clone().into(),id.clone().into(),a.principal.clone().into(),a.membership.clone().into(),digest.into(),ttl_seconds.into()])).await.map_err(|_|Error::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,$4,$5)",vec![owner.tenant.clone().into(),id.clone().into(),channel.into(),model.into(),revision.into()])).await.map_err(|_|Error::Unavailable)?;
            Ok((id,token))
        })
    }
    /// A current Channel owner can revoke only this Channel's Agent binding.
    /// The Agent may remain valid for separately authorized other Channels.
    pub(super) async fn revoke_channel(&self,a:&Actor,channel:&str,agent:&str)->Result<()> {
        if !valid(agent)||!valid(channel)||self.tenant.session.is_none(){return Err(Error::Invalid)}let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,a).await?;
            let credential=tx.query_one_raw(stmt("SELECT agent_id FROM pharos_agents.credentials WHERE tenant_id=$1 AND agent_id=$2 AND NOT revoked FOR SHARE",vec![owner.tenant.clone().into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
            if credential.is_none(){return Err(Error::Denied)}
            owner.channel(tx,a,channel).await?;
            let authorized=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active AND role='owner' FOR SHARE",vec![owner.tenant.clone().into(),channel.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if authorized.is_none(){return Err(Error::Denied)}
            let changed=tx.execute_raw(stmt("UPDATE pharos_agents.bindings SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND agent_id=$3 AND active",vec![owner.tenant.clone().into(),channel.into(),agent.into()])).await.map_err(|_|Error::Unavailable)?;
            if changed.rows_affected()!=1{return Err(Error::Denied)}Ok(())
        })
    }
    /// Self-revoke is a privilege reduction by the original exact membership;
    /// it remains allowed after Channel owner removal or downgrade.
    pub(super) async fn revoke(&self,a:&Actor,agent:&str)->Result<()> {
        if !valid(agent)||self.tenant.session.is_none(){return Err(Error::Invalid)}let owner=&self.tenant;
        with_tx!(owner,tx,{
            owner.authorize(tx,a).await?;
            let changed=tx.execute_raw(stmt("UPDATE pharos_agents.credentials SET revoked=true WHERE tenant_id=$1 AND agent_id=$2 AND principal_id=$3 AND membership_id=$4 AND NOT revoked",vec![owner.tenant.clone().into(),agent.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if changed.rows_affected()!=1{return Err(Error::Denied)}Ok(())
        })
    }
}

#[cfg(test)]
mod pg_agent_fixture_tests {
 use super::*;
 use std::{io::Read,os::unix::fs::{MetadataExt,OpenOptionsExt,PermissionsExt},path::{Path,PathBuf}};
 use tracing::instrument::WithSubscriber;
 fn fixture_read(path:&Path)->std::result::Result<Vec<u8>,()> {
  let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|_|())?;
  let m=file.metadata().map_err(|_|())?;
  if !path.is_absolute()||!m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.permissions().mode()&0o777!=0o600||m.len()>65536{return Err(())}
  let mut b=Vec::new();Read::by_ref(&mut file).take(65537).read_to_end(&mut b).map_err(|_|())?;if b.is_empty()||b.len()>65536{return Err(())}Ok(b)
 }
 fn fixture_target(raw:&str,manifest:&serde_json::Value,role_key:&str)->std::result::Result<Vec<String>,()> {
  let u=url::Url::parse(raw).map_err(|_|())?;let encoded=u.password().filter(|v|!v.is_empty()).ok_or(())?;
  let q=format!("p={}",encoded.replace('+',"%2B"));let decoded=url::form_urlencoded::parse(q.as_bytes()).next().map(|(_,v)|v.into_owned()).ok_or(())?;
  let field=|k:&str|manifest.get(k).and_then(serde_json::Value::as_str).ok_or(());
  if decoded.is_empty()||u.scheme()!="postgresql"||u.host_str()!=Some("127.0.0.1")||field("fixture_kind")?!="owned-synthetic-postgres"||field("host")?!="127.0.0.1"||u.username()!=field(role_key)?||u.path().strip_prefix('/')!=Some(field("database")?)||u.port().map(u64::from)!=manifest.get("port").and_then(serde_json::Value::as_u64)||u.query().is_some()||u.fragment().is_some(){return Err(())}
  Ok(vec![raw.to_owned(),encoded.to_owned(),decoded])
 }
 async fn fixture_pid<C:ConnectionTrait>(db:&C)->std::result::Result<i32,()> {db.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())}
 async fn fixture_wait_blocked<C:ConnectionTrait>(db:&C,holder:i32,waiter:i32)->bool {
  let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);
  while tokio::time::Instant::now()<deadline {
   let q=stmt("SELECT $1::int=ANY(pg_catalog.pg_blocking_pids($2::int)) AS blocked",vec![holder.into(),waiter.into()]);
   if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,db.query_one_raw(q)).await {if row.try_get::<bool>("","blocked").ok()==Some(true){return true}}
   tokio::time::sleep(std::time::Duration::from_millis(20)).await;
  } false
 }
 /// Dedicated synthetic Worker v4 plus pharos_agents fixture only. Test constructs private authority to
 /// exercise the kernel; this does not bypass the production catalog gate.
 #[tokio::test]
 #[ignore = "requires fresh isolated PG18 business v5 and synthetic fixture config"]
 async fn agent_scope_and_revocation_serialize_across_checked_pools() {
  let stage=std::cell::Cell::new("config");
  let result:std::result::Result<(),()>=async {
   let path=PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
   let cfg:serde_json::Value=serde_json::from_slice(&fixture_read(&path)?).map_err(|_|())?;
   let manifest_path=PathBuf::from(std::env::var_os("PHAROS_PG_FIXTURE_MANIFEST").ok_or(())?);
   let pin=std::env::var("PHAROS_PG_FIXTURE_MANIFEST_SHA256").map_err(|_|())?;let bytes=fixture_read(&manifest_path)?;
   if format!("{:x}",Sha256::digest(&bytes))!=pin{return Err(())}let fixture:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|())?;
   let get=|key:&str|cfg.get(key).and_then(serde_json::Value::as_str).map(str::to_owned).ok_or(());
   let app=get("app_url")?;let migration=get("migration_url")?;let tenant=get("tenant_a")?;let principal=get("principal_a")?;let member=get("membership_a")?;let org=get("organization_a")?;
   let session_id=format!("agent-fixture-{}",uuid::Uuid::new_v4());let token=uuid::Uuid::new_v4().to_string();let other_token=uuid::Uuid::new_v4().to_string();
   let mut needles=fixture_target(&app,&fixture,"app_role")?;needles.extend(fixture_target(&migration,&fixture,"migration_role")?);needles.extend([token.clone(),other_token.clone()]);
   let guard=crate::identity::PgSecretGuard::new(needles);
   let run:std::result::Result<(),()>=async {
    stage.set("identity");let first=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;let second=crate::identity::PgIdentityStore::open(&app).await.map_err(|_|())?;
    let owner=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
    stage.set("agent_catalog");validate_agents_namespace(&first).await.map_err(|_|())?;
    let checked_id=crate::control::initializer::checked_identity(&first).await.map_err(|_|())?;
    // Exact source candidate: requires a fresh isolated directory-v2 schema.
    directory_catalog::fixture_acl_drift(&owner,&first.database(),&checked_id).await.map_err(|_|())?;

    owner.execute_unprepared("CREATE VIEW pharos_agents.fixture_unexpected AS SELECT 1").await.map_err(|_|())?;
    let rejected=super::super::agent_catalog::validate(&owner,&checked_id.1,&checked_id.2).await.is_err();
    let removed=owner.execute_unprepared("DROP VIEW pharos_agents.fixture_unexpected").await.is_ok();if !rejected||!removed{return Err(())}
    let drift=owner.begin().await.map_err(|_|())?;let role=format!("\"{}\"",checked_id.2.replace('"',"\"\""));
    let revoked=drift.execute_unprepared(&format!("REVOKE UPDATE (lock_marker) ON pharos_agents.credentials FROM {role}")).await.is_ok();
    let rejected=if revoked {super::super::agent_catalog::validate(&drift,&checked_id.1,&checked_id.2).await.is_err()}else{false};
    let rolled=drift.rollback().await.is_ok();if !revoked||!rejected||!rolled{return Err(())}
    validate_agents_namespace(&first).await.map_err(|_|())?;
    owner.execute_raw(stmt("INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec![session_id.clone().into(),token.clone().into(),principal.clone().into()])).await.map_err(|_|())?;
    let authority=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-agent-fixture-secret-0123456789").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&first).await.map_err(|_|())?;
    let other_user=format!("agent-user-{}",uuid::Uuid::new_v4());let other_member=format!("agent-member-{}",uuid::Uuid::new_v4());let other_session=format!("agent-session-{}",uuid::Uuid::new_v4());let other_email=format!("{}@fixture.invalid",other_user);
    owner.execute_raw(stmt("INSERT INTO pharos_identity.\"user\"(id,name,email,\"emailVerified\",\"createdAt\",\"updatedAt\") VALUES($1,'Other',$2,false,now(),now())",vec![other_user.clone().into(),other_email.into()])).await.map_err(|_|())?;
    owner.execute_raw(stmt("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES($1,$2,$3,'member',now())",vec![other_member.clone().into(),org.clone().into(),other_user.clone().into()])).await.map_err(|_|())?;
    owner.execute_raw(stmt("INSERT INTO pharos_identity.session(id,token,\"userId\",\"expiresAt\",\"createdAt\",\"updatedAt\") VALUES($1,$2,$3,now()+interval '1 hour',now(),now())",vec![other_session.into(),other_token.clone().into(),other_user.clone().into()])).await.map_err(|_|())?;
    let mut headers=axum::http::HeaderMap::new();headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {token}").parse().map_err(|_|())?);
    let session=authority.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
    if !session.matches(&first)||session.matches(&second){return Err(())}
    let tenant_id=crate::TenantId::parse(&tenant).map_err(|_|())?;let actor=Actor{principal:principal.clone(),membership:member.clone()};
    let mut checked=CheckedTenant::open(&first,&tenant_id,&principal).await.map_err(|_|())?;checked.require_session(session.session_id());
    let channel=checked.create_channel(&actor,"Agent fixture","agent-fixture-channel").await.map_err(|_|())?;
    let human=PgAgentAuthority{tenant:checked,binding:first.identity_binding()};
    stage.set("register");let (_id,bearer)=human.register(&actor,&channel,"fixture-model",1,600).await.map_err(|_|())?;
    let (_id2,bearer2)=human.register(&actor,&channel,"fixture-model",1,600).await.map_err(|_|())?;
    let (_self_id,self_bearer)=human.register(&actor,&channel,"self-revoke-model",1,600).await.map_err(|_|())?;
    let (_leave_id,leave_bearer)=human.register(&actor,&channel,"leave-model",1,600).await.map_err(|_|())?;
    let mut secret_needles=fixture_target(&app,&fixture,"app_role")?;secret_needles.extend(fixture_target(&migration,&fixture,"migration_role")?);secret_needles.extend([token.clone(),other_token.clone(),bearer.clone(),bearer2.clone(),leave_bearer.clone(),self_bearer.clone()]);
    let inner_guard=crate::identity::PgSecretGuard::new(secret_needles);
    let checked_result:std::result::Result<(),()>=async {
     let agent=human.authenticate(&bearer,&channel).await.map_err(|_|())?;
     let agent2=human.authenticate(&bearer2,&channel).await.map_err(|_|())?;if agent.agent==agent2.agent{return Err(())}
     let second_auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-agent-fixture-secret-0123456789").base_url("http://localhost:12345".to_owned()).base_path("/auth"),&second).await.map_err(|_|())?;
     let second_session=second_auth.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;if !second_session.matches(&second){return Err(())}
     let mut other=CheckedTenant::open(&second,&tenant_id,&principal).await.map_err(|_|())?;other.require_session(second_session.session_id());
     let other=PgAgentAuthority{tenant:other,binding:second.identity_binding()};
     if !matches!(other.begin(&agent).await,Err(Error::Denied)){return Err(())}
     #[cfg(feature="superagent")]
     {
     // A genuine authenticated human message and its provenance are committed
     // together. Rolling back the derived intent must leave no source row.
     let untrusted=human.tenant.send(&actor,&channel,None,"ordinary source","ordinary-source-key").await.map_err(|_|())?;
     let conflict=matches!(human.send_authenticated_main(&actor,&channel,"ordinary source","ordinary-source-key").await,Err(Error::Conflict));
     let fabricated:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_superagent.local_message_provenance WHERE tenant=$1 AND channel=$2 AND message=$3",vec![tenant.clone().into(),channel.clone().into(),untrusted.into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if !conflict||fabricated!=0{return Err(())}
     let message=human.send_authenticated_main(&actor,&channel,"synthetic source","source-test-message").await.map_err(|_|())?;
     let rollback_intent=format!("rollback-{}",uuid::Uuid::new_v4());
     let mut rollback_tx=human.begin(&agent).await.map_err(|_|())?;
     rollback_tx.admit_channel_main_source(&agent,&message,&rollback_intent).await.map_err(|_|())?;
     rollback_tx.rollback().await.map_err(|_|())?;
     let left:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_superagent.source_intent WHERE tenant=$1 AND channel=$2 AND id=$3",vec![tenant.clone().into(),channel.clone().into(),rollback_intent.into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
     if left!=0{return Err(())}
     // Two independently checked pools race the first admission of the same
     // authenticated message. Both must return the one persisted run.
     let replay_proof=other.authenticate(&bearer,&channel).await.map_err(|_|())?;
     let replay_subscription=format!("source-sub-{}",uuid::Uuid::new_v4());let digest="00".repeat(32);
     human.issue_subscription(&actor,superagent_adapter::SubscriptionVersion{id:&replay_subscription,version:1,channel:&channel,principal:&agent.principal,member:&agent.member,agent:&agent.agent,model:&agent.model,revision:agent.revision,human_allow_members:false,human_max_wait_seconds:60,model_config_digest:&digest,steps:2,tools:1,budget_ms:60000}).await.map_err(|_|())?;
     let first_tx=human.begin(&agent).await.map_err(|_|())?;let second_tx=other.begin(&replay_proof).await.map_err(|_|())?;
     let first_admission_barrier=std::sync::Arc::new(tokio::sync::Barrier::new(2));
     let left=source_admission::FIRST_ADMISSION_BARRIER.scope(first_admission_barrier.clone(),first_tx.enqueue_channel_main(&agent,&message,&replay_subscription,1));
     let right=source_admission::FIRST_ADMISSION_BARRIER.scope(first_admission_barrier.clone(),second_tx.enqueue_channel_main(&replay_proof,&message,&replay_subscription,1));
     let both=tokio::time::timeout(std::time::Duration::from_secs(5),async {tokio::join!(left,right)}).await.map_err(|_|())?;
     let first_run=both.0.map_err(|_|())?;let second_run=both.1.map_err(|_|())?;if first_run!=second_run{return Err(())}
     let rows:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_superagent.run_source x JOIN pharos_superagent.source_intent i ON (i.tenant,i.channel,i.id)=(x.tenant,x.channel,x.intent) WHERE i.tenant=$1 AND i.channel=$2 AND i.agent=$3 AND i.source_message=$4",vec![tenant.clone().into(),channel.clone().into(),agent.agent.clone().into(),message.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if rows!=1{return Err(())}
     // Execute a real fixed reply against the persisted source. Compare the
     // first result with terminal replay and inspect the canonical message row.
     human.set_channel_post(&actor,&channel,&agent.agent,true).await.map_err(|_|())?;
     let lease=human.begin(&agent).await.map_err(|_|())?.acquire_run(&agent,&channel,&agent.model,agent.revision,&first_run).await.map_err(|_|())?;
     let turn=format!("source-turn-{}",uuid::Uuid::new_v4());let call=format!("source-call-{}",uuid::Uuid::new_v4());let op=format!("source-op-{}",uuid::Uuid::new_v4());
     owner.execute_raw(stmt("INSERT INTO pharos_superagent.model_turns(tenant,run,turn_id,step,state,assistant) VALUES($1,$2,$3,1,'applied','{}')",vec![tenant.clone().into(),first_run.clone().into(),turn.clone().into()])).await.map_err(|_|())?;
     let args=serde_json::json!({"messageId":message,"body":"synthetic reply"}).to_string();
     owner.execute_raw(stmt("INSERT INTO pharos_superagent.model_tools(tenant,run,turn_id,call_id,ordinal,operation_id,name,arguments,state) VALUES($1,$2,$3,$4,0,$5,'reply_channel_message',$6,'unknown')",vec![tenant.clone().into(),first_run.clone().into(),turn.into(),call.clone().into(),op.into(),args.into()])).await.map_err(|_|())?;
     let first_wire=human.begin(&agent).await.map_err(|_|())?.execute_fixed_tool(&agent,&lease,&call).await.map_err(|_|())?;
     let replay_wire=human.begin(&agent).await.map_err(|_|())?.execute_fixed_tool(&agent,&lease,&call).await.map_err(|_|())?;if first_wire!=replay_wire{return Err(())}
     let reply_count:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND reply_id=$3 AND author_kind='agent' AND author_actor_id=$4 AND author_session_ref IS NULL AND body='synthetic reply'",vec![tenant.clone().into(),channel.clone().into(),message.clone().into(),agent.agent.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if reply_count!=1{return Err(())}
     human.set_channel_post(&actor,&channel,&agent.agent,false).await.map_err(|_|())?;
     // Owner-issued scoped channel.post starts denied, allows exactly the
     // live Agent credential after grant, and denies again after revocation.
     let mut post_tx=human.begin(&agent).await.map_err(|_|())?;let post_scope=post_tx.authorize(&agent,&channel,&agent.model,agent.revision).await.map_err(|_|())?;
     let initially_denied=matches!(post_tx.checked_agent_session(&post_scope,&agent).await,Err(Error::Denied));let end=post_tx.rollback().await.is_ok();if !initially_denied||!end{return Err(())}
     human.set_channel_post(&actor,&channel,&agent.agent,true).await.map_err(|_|())?;
     let mut post_tx=human.begin(&agent).await.map_err(|_|())?;let post_scope=post_tx.authorize(&agent,&channel,&agent.model,agent.revision).await.map_err(|_|())?;
     let permitted=matches!(post_tx.checked_agent_session(&post_scope,&agent).await,Ok(None));let end=post_tx.rollback().await.is_ok();if !permitted||!end{return Err(())}
     human.set_channel_post(&actor,&channel,&agent.agent,false).await.map_err(|_|())?;
     let mut post_tx=human.begin(&agent).await.map_err(|_|())?;let post_scope=post_tx.authorize(&agent,&channel,&agent.model,agent.revision).await.map_err(|_|())?;
     let revoked=matches!(post_tx.checked_agent_session(&post_scope,&agent).await,Err(Error::Denied));let end=post_tx.rollback().await.is_ok();if !revoked||!end{return Err(())}
     // Real two-pool consent-revocation contention. The source lock belongs to
     // the first checked transaction and the revoker uses a different pool.
     let consent_id=format!("consent-{}",uuid::Uuid::new_v4());
     let intent_id=format!("intent-{}",uuid::Uuid::new_v4());
     human.issue_direct_source(&actor,&channel,&agent.agent,&intent_id,&consent_id,"synthetic direct message",&["create_thread".to_owned()],&[],600).await.map_err(|_|())?;
     let mut source_tx=human.begin(&agent).await.map_err(|_|())?;
     let (_, _source)=source_tx.authorize_with_source(&agent,&intent_id).await.map_err(|_|())?;
     let holder_pid:i32=source_tx.tx.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
     let revoke=other.revoke_direct_source(&actor,&channel,&consent_id,1);
     tokio::pin!(revoke);
     let blocked=tokio::time::timeout(std::time::Duration::from_secs(3),async {
      loop {tokio::select! {
       _=&mut revoke => return false,
       _=tokio::time::sleep(std::time::Duration::from_millis(20)) => {
        let row=owner.query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity a WHERE a.datname=current_database() AND $1::int=ANY(pg_catalog.pg_blocking_pids(a.pid))) AS blocked",vec![holder_pid.into()])).await;
        if row.ok().flatten().and_then(|r|r.try_get::<bool>("","blocked").ok())==Some(true){return true}
       }
      }}
     }).await.unwrap_or(false);
     let released=source_tx.rollback().await.is_ok();
     if !blocked || !released {return Err(())}
     tokio::time::timeout(std::time::Duration::from_secs(5),&mut revoke).await.map_err(|_|())?.map_err(|_|())?;
     let mut denied_tx=human.begin(&agent).await.map_err(|_|())?;
     let denied=matches!(denied_tx.authorize_with_source(&agent,&intent_id).await,Err(Error::Denied));
     let rolled=denied_tx.rollback().await.is_ok();if !denied||!rolled{return Err(())}
     }
     let first_pid:i32=first.database().query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
     let second_pid:i32=second.database().query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;if first_pid==second_pid{return Err(())}
     stage.set("revocation_authority");
     let mut other_headers=axum::http::HeaderMap::new();other_headers.insert(axum::http::header::AUTHORIZATION,format!("Bearer {other_token}").parse().map_err(|_|())?);
     let other_session_proof=second_auth.authenticate(&other_headers).await.map_err(|_|())?.ok_or(())?;if !other_session_proof.matches(&second){return Err(())}
     let mut other_checked=CheckedTenant::open(&second,&tenant_id,&other_user).await.map_err(|_|())?;other_checked.require_session(other_session_proof.session_id());
     let other_human=PgAgentAuthority{tenant:other_checked,binding:second.identity_binding()};let other_actor=Actor{principal:other_user.clone(),membership:other_member.clone()};
     owner.execute_raw(stmt("INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role) VALUES($1,$2,$3,$4,'member')",vec![tenant.clone().into(),channel.clone().into(),other_user.clone().into(),other_member.clone().into()])).await.map_err(|_|())?;
     // Synthetic dedicated-PG test: real same-pool sessions and a real
     // credential row; fixture constructors bypass only the unmeasured catalog.
     let node_token=format!("phn1_{:x}",Sha256::digest(uuid::Uuid::new_v4().as_bytes()));let _node_guard=crate::identity::PgSecretGuard::new(vec![node_token.clone()]);
     let node_id=format!("fixture-node-{}",uuid::Uuid::new_v4());let node_digest=Sha256::digest(node_token.as_bytes()).to_vec();
     owner.execute_raw(stmt("INSERT INTO pharos_nodes.guards(tenant,principal) VALUES($1,$2) ON CONFLICT DO NOTHING",vec![tenant.clone().into(),principal.clone().into()])).await.map_err(|_|())?;
     owner.execute_raw(stmt("INSERT INTO pharos_nodes.credentials(digest,tenant,principal,node_id,local_id,public_key,membership_id) VALUES($1,$2,$3,$4,'fixture-host','fixture-key',$5)",vec![node_digest.into(),tenant.clone().into(),principal.clone().into(),node_id.clone().into(),member.clone().into()])).await.map_err(|_|())?;
     // Synthetic persisted grant tests the checked human facade, not Node publication.
     owner.execute_raw(stmt("INSERT INTO pharos_business.worker_grants(tenant_id,channel_id,grant_id,node_id,owner_principal,owner_membership,session_ref,project_ref,expires_at,revision,enabled) VALUES($1,$2,'human-worker-grant',$3,$4,$5,'synthetic-session',NULL,clock_timestamp()+interval '10 minutes',1,true)",vec![tenant.clone().into(),channel.clone().into(),node_id.clone().into(),principal.clone().into(),member.clone().into()])).await.map_err(|_|())?;
     let human_worker=human_worker::PgHumanWorker::open(&first,&tenant_id,&session).await.map_err(|_|())?;
     let targets=human_worker.targets(&channel).await.map_err(|_|())?;
     if !targets.iter().any(|v|v.node_id==node_id && v.grant_id=="human-worker-grant" && v.session_ref=="synthetic-session" && v.revision==1){return Err(())}
     let worker_thread=human.tenant.create_thread(&actor,&channel,"Human Worker","human-worker-thread").await.map_err(|_|())?;
     let worker_task=human.tenant.create_task(&actor,&worker_thread,"human-worker-task","synthetic objective","required").await.map_err(|_|())?;
     let operation=human_worker.dispatch("human-worker-dispatch",&worker_thread,&node_id,"human-worker-grant",worker_task.revision).await.map_err(|_|())?;
     if human_worker.dispatch("human-worker-dispatch",&worker_thread,&node_id,"human-worker-grant",worker_task.revision).await.map_err(|_|())?!=operation{return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_business.worker_grants SET enabled=false WHERE tenant_id=$1 AND channel_id=$2 AND grant_id='human-worker-grant'",vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;
     if human_worker.targets(&channel).await.map_err(|_|())?.iter().any(|v|v.grant_id=="human-worker-grant"){return Err(())}
     if human_worker.dispatch("human-worker-dispatch",&worker_thread,&node_id,"human-worker-grant",worker_task.revision).await.map_err(|_|())?!=operation{return Err(())}
     if human_worker.dispatch("human-worker-new-key",&worker_thread,&node_id,"human-worker-grant",worker_task.revision).await.is_ok(){return Err(())}
     let evidence=owner.query_one_raw(stmt("SELECT (SELECT count(*)::bigint FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND thread_id=$2) AS attempts,(SELECT count(*)::bigint FROM pharos_business.receipts WHERE tenant_id=$1 AND operation='task-operation' AND object_id=$3) AS receipts,(SELECT revision FROM pharos_business.tasks WHERE tenant_id=$1 AND thread_id=$2 AND state='queued') AS revision",vec![tenant.clone().into(),worker_thread.clone().into(),operation.clone().into()])).await.map_err(|_|())?.ok_or(())?;
     if evidence.try_get::<i64>("","attempts").map_err(|_|())?!=1 || evidence.try_get::<i64>("","receipts").map_err(|_|())?!=1 || evidence.try_get::<i64>("","revision").map_err(|_|())?!=worker_task.revision+1{return Err(())}
     let p1=projects_pg::PgProjects::fixture_open(&first,&tenant_id,&session,&member).await.map_err(|_|())?;
     let p2=projects_pg::PgProjects::fixture_open(&second,&tenant_id,&second_session,&member).await.map_err(|_|())?;
     let location=projects_pg::Location{host_id:"fixture-host".into(),path:"/synthetic/checkout".into()};
     let results=tokio::time::timeout(std::time::Duration::from_secs(5),async {tokio::join!(p1.create("project-key","Synthetic",location.clone()),p2.create("project-key","Synthetic",location.clone()))}).await.map_err(|_|())?;
     let (project_a,created_a)=results.0.map_err(|_|())?;let (project_b,created_b)=results.1.map_err(|_|())?;if project_a.project_id!=project_b.project_id||created_a==created_b{return Err(())}
     let node=directory_pg::PgDirectory::fixture_node(&first,&tenant_id,&node_token).await.map_err(|_|())?;
     let last=node.heartbeat("Synthetic Node").await.map_err(|_|())?;
     let channels=Vec::<String>::new();let published=node.publish(directory_pg::Publish{session:"fixture-session",name:"Published only",provider:None,project:Some(&project_a.project_id),channels:&channels}).await.map_err(|_|())?;
     if published.last_seen!=Some(last)||published.project.as_deref()!=Some(project_a.project_id.as_str()){return Err(())}
     let reader=directory_pg::PgDirectory::fixture_human(&first,&tenant_id,&session,&member).await.map_err(|_|())?;
     let visible=reader.list_sessions().await.map_err(|_|())?;if visible.len()!=1||visible[0].session!="fixture-session"{return Err(())}
     let foreign=directory_pg::PgDirectory::fixture_human(&second,&tenant_id,&other_session_proof,&other_member).await.map_err(|_|())?;
     if !foreign.list_sessions().await.map_err(|_|())?.is_empty(){return Err(())}
     // A current-member row lock from another connection must block the
     // same-pool session list; release preserves the original member.
     let held_member=owner.begin().await.map_err(|_|())?;
     held_member.execute_raw(stmt("UPDATE pharos_identity.member SET role=role WHERE id=$1",vec![other_member.clone().into()])).await.map_err(|_|())?;
     let holder:i32=held_member.query_one_raw(stmt("SELECT pg_backend_pid() AS pid",vec![])).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
     let waiting=foreign.list_sessions();tokio::pin!(waiting);
     let blocked=tokio::time::timeout(std::time::Duration::from_secs(3),async {loop {tokio::select! {_=&mut waiting=>return false,_=tokio::time::sleep(std::time::Duration::from_millis(20))=>{
      let row=first.database().query_one_raw(stmt("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_stat_activity a WHERE a.datname=current_database() AND $1::int=ANY(pg_catalog.pg_blocking_pids(a.pid))) AS blocked",vec![holder.into()])).await;
      if row.ok().flatten().and_then(|r|r.try_get::<bool>("","blocked").ok())==Some(true){return true}
     }}}}).await.unwrap_or(false);
     let released=held_member.rollback().await.is_ok();if !blocked||!released{return Err(())}
     if !tokio::time::timeout(std::time::Duration::from_secs(5),&mut waiting).await.map_err(|_|())?.map_err(|_|())?.is_empty(){return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_directory.presence SET last_seen=clock_timestamp()-interval '121 seconds' WHERE tenant=$1 AND node_id=$2",vec![tenant.clone().into(),node_id.clone().into()])).await.map_err(|_|())?;
     let stale=reader.list_sessions().await.map_err(|_|())?;if stale.len()!=1||stale[0].presence!="stale"{return Err(())}
     let foreign_project=format!("{}",uuid::Uuid::new_v4());
     owner.execute_raw(stmt("INSERT INTO pharos_projects.projects(tenant,project_id,name) VALUES($1,$2,'Other tenant')",vec![format!("other-{}",uuid::Uuid::new_v4()).into(),foreign_project.clone().into()])).await.map_err(|_|())?;
     let denied=node.publish(directory_pg::Publish{session:"fixture-session",name:"Changed",provider:None,project:Some(&foreign_project),channels:&channels}).await;
     if !matches!(denied,Err(Error::Invalid)){return Err(())}
     let retained=reader.list_sessions().await.map_err(|_|())?;if retained.len()!=1||retained[0].name!="Published only"||retained[0].project.as_deref()!=Some(project_a.project_id.as_str()){return Err(())}
     let before_count:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_agents.credentials WHERE tenant_id=$1",vec![tenant.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
     if !matches!(other_human.register(&other_actor,&channel,"unauthorized-model",1,600).await,Err(Error::Denied)){return Err(())}
     if !matches!(other_human.revoke_channel(&other_actor,&channel,&agent2.agent).await,Err(Error::Denied)){return Err(())}
     let after_count:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_agents.credentials WHERE tenant_id=$1",vec![tenant.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;if before_count!=after_count{return Err(())}
     let unchanged=human.authenticate(&bearer2,&channel).await.is_ok();if !unchanged{return Err(())}
     let stale=Actor{principal:principal.clone(),membership:format!("replacement-{}",uuid::Uuid::new_v4())};
     if !matches!(human.revoke(&stale,&agent2.agent).await,Err(Error::Denied)){return Err(())}if human.authenticate(&bearer2,&channel).await.is_err(){return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role='owner' WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),other_user.clone().into(),other_member.clone().into()])).await.map_err(|_|())?;
     #[cfg(feature="superagent")]
     {
     // Opposite Agent/human pairs share the same two membership rows.
     // Both transactions use the same sorted lock order and finish naturally.
     let (_,reverse_token)=other_human.register(&other_actor,&channel,"reverse-model",1,600).await.map_err(|_|())?;
     let _reverse_guard=crate::identity::PgSecretGuard::new(vec![reverse_token.clone()]);
     let reverse_proof=other_human.authenticate(&reverse_token,&channel).await.map_err(|_|())?;
     let a_intent=format!("opposite-a-{}",uuid::Uuid::new_v4());let a_consent=format!("opposite-c-a-{}",uuid::Uuid::new_v4());
     let b_intent=format!("opposite-b-{}",uuid::Uuid::new_v4());let b_consent=format!("opposite-c-b-{}",uuid::Uuid::new_v4());
     other_human.issue_direct_source(&other_actor,&channel,&agent.agent,&a_intent,&a_consent,"first",&[],&[],600).await.map_err(|_|())?;
     human.issue_direct_source(&actor,&channel,&reverse_proof.agent,&b_intent,&b_consent,"second",&[],&[],600).await.map_err(|_|())?;
     let opposite=tokio::time::timeout(std::time::Duration::from_secs(5),async {
      let left=async {let mut tx=human.begin(&agent).await.map_err(|_|())?;let ok=tx.authorize_with_source(&agent,&a_intent).await.is_ok();let end=tx.rollback().await.is_ok();if ok&&end{Ok(())}else{Err(())}};
      let right=async {let mut tx=other_human.begin(&reverse_proof).await.map_err(|_|())?;let ok=tx.authorize_with_source(&reverse_proof,&b_intent).await.is_ok();let end=tx.rollback().await.is_ok();if ok&&end{Ok(())}else{Err(())}};
      tokio::join!(left,right)
     }).await.map_err(|_|())?;opposite.0?;opposite.1?;
     // Expiry is checked against the database clock after locks, not issuance.
     let exp_intent=format!("expires-i-{}",uuid::Uuid::new_v4());let exp_consent=format!("expires-c-{}",uuid::Uuid::new_v4());
     human.issue_direct_source(&actor,&channel,&agent.agent,&exp_intent,&exp_consent,"expires",&[],&[],1).await.map_err(|_|())?;
     let expiry_blocker=owner.begin().await.map_err(|_|())?;
     expiry_blocker.execute_raw(stmt("UPDATE pharos_superagent.source_consent SET revoked=revoked WHERE tenant=$1 AND channel=$2 AND id=$3 AND version=1",vec![tenant.clone().into(),channel.clone().into(),exp_consent.clone().into()])).await.map_err(|_|())?;
     let wait_expiry=async {let mut tx=human.begin(&agent).await.map_err(|_|())?;let expired=matches!(tx.authorize_with_source(&agent,&exp_intent).await,Err(Error::Denied));let rolled=tx.rollback().await.is_ok();if expired&&rolled{Ok(())}else{Err(())}};
     tokio::pin!(wait_expiry);
     let still_waiting=tokio::time::timeout(std::time::Duration::from_millis(1200),&mut wait_expiry).await.is_err();
     let released=expiry_blocker.rollback().await.is_ok();if !still_waiting||!released{return Err(())}
     tokio::time::timeout(std::time::Duration::from_secs(5),&mut wait_expiry).await.map_err(|_|())??;
     }
     // Agent 2 stays valid until the later exact Channel owner control.
     stage.set("scope");let mut second_agent_tx=human.begin(&agent2).await.map_err(|_|())?;
     second_agent_tx.authorize(&agent2,&channel,"fixture-model",1).await.map_err(|_|())?;second_agent_tx.rollback().await.map_err(|_|())?;
     // Deleted Channel and downgraded owner cannot administer; neither changes the binding.
     owner.execute_raw(stmt("UPDATE pharos_business.channels SET deleted=true WHERE tenant_id=$1 AND channel_id=$2",vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;
     let deleted_denied=matches!(other_human.revoke_channel(&other_actor,&channel,&agent2.agent).await,Err(Error::Denied));
     owner.execute_raw(stmt("UPDATE pharos_business.channels SET deleted=false WHERE tenant_id=$1 AND channel_id=$2",vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;if !deleted_denied{return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role='member' WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),other_user.clone().into(),other_member.clone().into()])).await.map_err(|_|())?;
     if !matches!(other_human.revoke_channel(&other_actor,&channel,&agent2.agent).await,Err(Error::Denied)){return Err(())}if human.authenticate(&bearer2,&channel).await.is_err(){return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role='owner' WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),other_user.clone().into(),other_member.clone().into()])).await.map_err(|_|())?;
     // One credential, two genuine Channel binding rows: Channel A owner
     // revocation must not disable Channel B.
     let channel_b=human.tenant.create_channel(&actor,"Agent fixture B","agent-fixture-channel-b").await.map_err(|_|())?;
     owner.execute_raw(stmt("INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,'fixture-model',1)",vec![tenant.clone().into(),agent2.agent.clone().into(),channel_b.clone().into()])).await.map_err(|_|())?;
     if human.authenticate(&bearer2,&channel_b).await.is_err(){return Err(())}
     other_human.revoke_channel(&other_actor,&channel,&agent2.agent).await.map_err(|_|())?;
     if human.authenticate(&bearer2,&channel).await.is_ok()||human.authenticate(&bearer2,&channel_b).await.is_err(){return Err(())}
     // Self credential revoke applies to every Channel binding.
     let self_for_b=human.authenticate(&self_bearer,&channel).await.map_err(|_|())?;
     owner.execute_raw(stmt("INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,'fixture-model',1)",vec![tenant.clone().into(),self_for_b.agent.clone().into(),channel_b.clone().into()])).await.map_err(|_|())?;
     if human.authenticate(&self_bearer,&channel_b).await.is_err(){return Err(())}
     let leave_proof=human.authenticate(&leave_bearer,&channel).await.map_err(|_|())?;
     let self_proof=human.authenticate(&self_bearer,&channel).await.map_err(|_|())?;
     owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role='member' WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),principal.clone().into(),member.clone().into()])).await.map_err(|_|())?;
     let self_revoked=human.revoke(&actor,&self_proof.agent).await.is_ok();
     let restored=owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET role='owner' WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),principal.clone().into(),member.clone().into()])).await.is_ok();if !self_revoked||!restored||human.authenticate(&self_bearer,&channel_b).await.is_ok(){return Err(())}
     owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET active=false WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),principal.clone().into(),member.clone().into()])).await.map_err(|_|())?;
     let leave_revoked=human.revoke(&actor,&leave_proof.agent).await.is_ok();
     let restored=owner.execute_raw(stmt("UPDATE pharos_business.channel_members SET active=true WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![tenant.clone().into(),channel.clone().into(),principal.clone().into(),member.clone().into()])).await.is_ok();if !leave_revoked||!restored{return Err(())}

     let mut wrong_tx=human.begin(&agent).await.map_err(|_|())?;
     let wrong=matches!(wrong_tx.authorize(&agent,&channel,"other-model",1).await,Err(Error::Denied));wrong_tx.rollback().await.map_err(|_|())?;if !wrong{return Err(())}
     // Explicit owner fixture mutation is a negative control, not an online
     // deletion API. Reset each row before continuing the independent checks.
     for (sql,undo) in [
      ("UPDATE pharos_business.channels SET deleted=true WHERE tenant_id=$1 AND channel_id=$2","UPDATE pharos_business.channels SET deleted=false WHERE tenant_id=$1 AND channel_id=$2"),
      ("UPDATE pharos_business.tenant_lifecycle SET state='disabled' WHERE tenant_id=$1 AND $2::text<>''","UPDATE pharos_business.tenant_lifecycle SET state='ready' WHERE tenant_id=$1 AND $2::text<>''")
     ] {
      owner.execute_raw(stmt(sql,vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;
      let mut before=human.begin(&agent).await.map_err(|_|())?;let denied=before.authorize(&agent,&channel,"fixture-model",1).await.is_err();let rolled=before.rollback().await.is_ok();
      let reset=owner.execute_raw(stmt(undo,vec![tenant.clone().into(),channel.clone().into()])).await.is_ok();if !denied||!rolled||!reset{return Err(())}
     }
     let writer=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;let writer_pid=fixture_pid(&writer).await?;if writer_pid==first_pid{return Err(())}
     for (sql,undo) in [
      ("UPDATE pharos_business.channels SET deleted=true WHERE tenant_id=$1 AND channel_id=$2","UPDATE pharos_business.channels SET deleted=false WHERE tenant_id=$1 AND channel_id=$2"),
      ("UPDATE pharos_business.tenant_lifecycle SET state='disabled' WHERE tenant_id=$1 AND $2::text<>''","UPDATE pharos_business.tenant_lifecycle SET state='ready' WHERE tenant_id=$1 AND $2::text<>''")
     ] {
      let mut held=human.begin(&agent).await.map_err(|_|())?;held.authorize(&agent,&channel,"fixture-model",1).await.map_err(|_|())?;
      let w=writer.clone();let tenant_arg=tenant.clone();let channel_arg=channel.clone();let dispatch=tracing::dispatcher::get_default(|d|d.clone());
      let mut change=tokio::spawn(async move {w.execute_raw(stmt(sql,vec![tenant_arg.into(),channel_arg.into()])).await}.with_subscriber(dispatch));
      let blocked=fixture_wait_blocked(&owner,first_pid,writer_pid).await;let released=held.rollback().await.is_ok();
      let done=tokio::time::timeout(std::time::Duration::from_secs(10),&mut change).await;
      if done.is_err(){change.abort();let _=change.await;return Err(())}
      let reset=owner.execute_raw(stmt(undo,vec![tenant.clone().into(),channel.clone().into()])).await.is_ok();
      if !blocked||!released||!matches!(done,Ok(Ok(Ok(_))))||!reset{return Err(())}
     }
     let mut tx=human.begin(&agent).await.map_err(|_|())?;
     tx.authorize(&agent,&channel,"fixture-model",1).await.map_err(|_|())?;
     let actor2=actor.clone();let agent_id=agent.agent.clone();let dispatch=tracing::dispatcher::get_default(|d|d.clone());
     let mut revoke=tokio::spawn(async move {other.revoke(&actor2,&agent_id).await}.with_subscriber(dispatch));
     let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(3);let mut blocked=false;
     while tokio::time::Instant::now()<deadline {
      let check=stmt("SELECT $1::int=ANY(pg_catalog.pg_blocking_pids($2::int)) AS blocked",vec![first_pid.into(),second_pid.into()]);
      if let Ok(Ok(Some(row)))=tokio::time::timeout_at(deadline,owner.query_one_raw(check)).await {if row.try_get::<bool>("","blocked").ok()==Some(true){blocked=true;break}}
      tokio::time::sleep(std::time::Duration::from_millis(20)).await;
     }
     let released=tx.rollback().await.is_ok();
     let outcome=tokio::time::timeout(std::time::Duration::from_secs(10),&mut revoke).await;
     if outcome.is_err(){revoke.abort();let _=revoke.await;return Err(())}
     if !blocked||!released||!matches!(outcome,Ok(Ok(Ok(())))){return Err(())}
     // Register under the separate real principal before deleting its exact
     // BetterAuth member, then recreate the same principal with a new member ID.
     let (_replacement_agent,replacement_bearer)=other_human.register(&other_actor,&channel,"replacement-model",1,600).await.map_err(|_|())?;
     let mut replacement_needles=fixture_target(&app,&fixture,"app_role")?;replacement_needles.extend(fixture_target(&migration,&fixture,"migration_role")?);replacement_needles.extend([token.clone(),other_token.clone(),bearer.clone(),bearer2.clone(),leave_bearer.clone(),self_bearer.clone(),replacement_bearer.clone()]);
     let replacement_guard=crate::identity::PgSecretGuard::new(replacement_needles);
     let replacement_result:std::result::Result<(),()>=async {
     let old_proof=other_human.authenticate(&replacement_bearer,&channel).await.map_err(|_|())?;
     let new_member=format!("agent-rejoined-{}",uuid::Uuid::new_v4());
     owner.execute_raw(stmt("DELETE FROM pharos_identity.member WHERE id=$1 AND \"organizationId\"=$2 AND \"userId\"=$3",vec![other_member.clone().into(),org.clone().into(),other_user.clone().into()])).await.map_err(|_|())?;
     owner.execute_raw(stmt("INSERT INTO pharos_identity.member(id,\"organizationId\",\"userId\",role,\"createdAt\") VALUES($1,$2,$3,'member',now())",vec![new_member.clone().into(),org.clone().into(),other_user.clone().into()])).await.map_err(|_|())?;
     let mut old_tx=other_human.begin(&old_proof).await.map_err(|_|())?;let old_denied=old_tx.authorize(&old_proof,&channel,"replacement-model",1).await.is_err();let rolled=old_tx.rollback().await.is_ok();if !old_denied||!rolled{return Err(())}
     let new_actor=Actor{principal:other_user.clone(),membership:new_member};if !matches!(other_human.revoke(&new_actor,&old_proof.agent).await,Err(Error::Denied)){return Err(())}
     let tenant_b_text=get("tenant_b")?;let tenant_b=crate::TenantId::parse(&tenant_b_text).map_err(|_|())?;
     let before_b:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_agents.credentials WHERE tenant_id=$1",vec![tenant_b_text.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
     if CheckedTenant::open(&second,&tenant_b,&other_user).await.is_ok(){return Err(())}
     let after_b:i64=owner.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_agents.credentials WHERE tenant_id=$1",vec![tenant_b_text.into()])).await.map_err(|_|())?.ok_or(())?.try_get("","n").map_err(|_|())?;
     if before_b!=after_b{return Err(())}Ok(())
     }.with_subscriber(replacement_guard.subscriber()).await;
     if !replacement_guard.safe_and_observed(){return Err(())}replacement_result?;
     stage.set("revoke");let mut tx=human.begin(&agent).await.map_err(|_|())?;let denied=matches!(tx.authorize(&agent,&channel,"fixture-model",1).await,Err(Error::Denied));tx.rollback().await.map_err(|_|())?;if !denied{return Err(())}Ok(())
    }.with_subscriber(inner_guard.subscriber()).await;
    if !inner_guard.safe_and_observed(){stage.set("agent_trace");return Err(())}checked_result
   }.with_subscriber(guard.subscriber()).await;
   if !guard.safe_and_observed(){stage.set("trace");return Err(())}run
  }.await;
  assert!(result.is_ok(),"agent fixture failed at {}; details suppressed",stage.get());
 }
}

#[cfg(feature = "superagent")]
#[path = "superagent_adapter.rs"]
pub(super) mod superagent_adapter;

#[cfg(feature = "superagent")]
#[path = "superagent_model.rs"]
pub(super) mod superagent_model;

#[cfg(feature = "superagent")]
#[path = "fixed_tools.rs"]
pub(super) mod fixed_tools;

#[cfg(feature = "superagent")]
#[path = "human_wait.rs"]
pub(super) mod human_wait;

#[cfg(feature = "superagent")]
#[path = "human_ledger.rs"]
pub(super) mod human_ledger;

#[cfg(all(test,feature="superagent"))]
#[path="human_deadline_barrier.rs"]
mod human_deadline_barrier;
#[cfg(all(test,feature="superagent"))]
#[path="human_deadline_case.rs"]
mod human_deadline_case;
#[cfg(all(test,feature="superagent"))]
#[path="human_deadline_fixture.rs"]
mod human_deadline_fixture;

#[cfg(all(feature = "identity", feature = "superagent-test"))]
#[path = "store/owner_http_test_support.rs"]
pub mod owner_http_test_support;

#[cfg(feature = "superagent")]
#[path = "human_wake.rs"]
mod human_wake;

#[cfg(feature = "superagent")]
#[path = "source_admission.rs"]
pub(super) mod source_admission;

#[path = "directory_pg.rs"] pub(super) mod directory_pg;
#[path = "projects_pg.rs"] pub(super) mod projects_pg;

#[path = "human_worker.rs"]
pub(super) mod human_worker;

// Private same-transaction Channel and thread HumanRequest implementations.
#[path = "channel_stream_domain.rs"]
pub(super) mod channel_stream_domain;
#[path = "generic_human_domain.rs"]
pub(super) mod generic_human_domain;
#[cfg(feature = "identity")]
#[path = "directory_catalog.rs"]
pub(super) mod directory_catalog;
#[cfg(feature = "identity")]
#[path = "directory_migration.rs"]
pub(super) mod directory_migration;

#[cfg(test)]
pub(super) struct ReceiptTestGate { pub tenant:String, pub thread:String, pub key:String, pub entered:tokio::sync::oneshot::Sender<i32>, pub release:tokio::sync::oneshot::Receiver<bool> }
#[cfg(test)]
pub(super) fn receipt_test_gate()->&'static std::sync::Mutex<Option<ReceiptTestGate>> { static GATE:std::sync::OnceLock<std::sync::Mutex<Option<ReceiptTestGate>>>=std::sync::OnceLock::new();GATE.get_or_init(||std::sync::Mutex::new(None)) }

#[cfg(all(feature="identity",feature="superagent-test"))]
#[path="receipt_test_support.rs"]
pub mod receipt_test_support;

#[path = "membership_domain.rs"]
pub(super) mod membership_domain;
#[path = "generic_agent_registry.rs"]
pub(super) mod generic_agent_registry;
#[cfg(test)]
#[path = "generic_agent_pg_fixture.rs"]
mod generic_agent_pg_fixture;

#[cfg(test)]
#[path = "membership_identity_fixture.rs"]
mod membership_identity_fixture;
#[cfg(test)]
#[path = "membership_pg_fixture.rs"]
mod membership_pg_fixture;

#[path = "root_migration.rs"]
pub(super) mod root_migration;
