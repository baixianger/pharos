//! Unintegrated Local coordinator candidate. Not reachable from the Host router.
//! It requires a checked same-identity Host constructor and the v3 migration.
mod delivery_crypto;
mod ledger;
pub use ledger::LocalLedgerError;
// Explicit offline operations only. They cannot replace an existing database;
// the migration requires the caller's exclusive maintenance lease.
pub use super::store::local_invite_migration::{migrate as migrate_offline,restore_to_new,BackupKind,MigrationError};
use self::delivery_crypto::{Context, DeliveryKey, DeliveryKeyRing, Envelope};
use super::{CheckedIdentity, IdentityAuth, IdentityMembership, SignupPolicy, extract_bound_session};
use crate::{TenantId, tenant_access::TenantAccess, maintenance::HostLease};
use axum::http::{HeaderMap, header};
use better_auth::{AuthError, prelude::{AuthRequest, HttpMethod}, plugins::organization::{OrganizationApi, InvitationTaskOwner, InvitationTaskReceipt}, store::{AtomicInvitationReceipt, AtomicReceiptRead, AtomicRevokeTarget, InvitationTransactionError}};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::{any::Any, fmt::Write, sync::Arc};
use zeroize::Zeroizing;

pub enum Outcome { Issued { invitation_id: String, email: String, role: String, token: Zeroizing<String>, expires_ms: i64 }, Denied, Conflict, Unavailable, Unknown }
pub enum RevokeOutcome { Revoked,Denied,Conflict,Unavailable,Unknown }
struct Decision(AtomicReceiptRead);
struct RevokeDecision(RevokeOutcome);
pub struct LocalAtomicInvitation {
    auth: IdentityAuth, tenants: Arc<TenantAccess<IdentityMembership>>, keys: Arc<DeliveryKeyRing>,
    lease: Arc<HostLease>, owner: InvitationTaskOwner, ledger: ledger::LocalAtomicLedger, identity: CheckedIdentity,
}
pub trait LocalManagedKeyResolver: Send + Sync {
    fn resolve(&self, reference:&str) -> Result<Zeroizing<[u8;32]>,()>;
}
#[derive(Clone)]
pub struct LocalManagedKeyVersion { pub version_id:String, pub reference:String }
#[derive(Clone)]
pub struct LocalManagedKeyConfig { pub active_version:String, pub versions:Vec<LocalManagedKeyVersion> }
pub struct CheckedInvitationAuth { auth:IdentityAuth, identity:CheckedIdentity }
impl CheckedInvitationAuth {
    /// Builds the authentication instance from the supplied checked store;
    /// callers cannot pair a separate identity pool with an arbitrary auth.
    pub async fn build(config:better_auth::AuthConfig, identity:&CheckedIdentity, signup:SignupPolicy)
        -> Result<Self,Outcome> {
        if identity.local_store().is_none() { return Err(Outcome::Unavailable); }
        let auth=identity.build_auth(config,signup).await.map_err(|_|Outcome::Unavailable)?;
        Ok(Self { auth, identity:identity.clone() })
    }
}
impl LocalAtomicInvitation {
    /// This remains fail-closed until verified v3 migration and legacy import.
    pub async fn open(auth:CheckedInvitationAuth, tenants:Arc<TenantAccess<IdentityMembership>>,
        lease:Arc<HostLease>, config:LocalManagedKeyConfig, resolver:&dyn LocalManagedKeyResolver)
        -> Result<Self,Outcome> {
        let identity=auth.identity.local_store().ok_or(Outcome::Unavailable)?;
        let root=identity.path().parent().ok_or(Outcome::Unavailable)?;
        if !lease.valid_for_root(root) || !tenants.matches_checked_store(&auth.identity)
            || config.versions.is_empty() || config.versions.len()>16 { return Err(Outcome::Unavailable); }
        let ledger=ledger::LocalAtomicLedger::from_checked(identity,lease.clone()).await.map_err(|_|Outcome::Unavailable)?;
        let mut versions=Vec::with_capacity(config.versions.len());
        for version in config.versions {
            if version.reference.is_empty() || version.reference.len()>512 || version.reference.chars().any(char::is_control) { return Err(Outcome::Unavailable); }
            let key=resolver.resolve(&version.reference).map_err(|_|Outcome::Unavailable)?;
            versions.push(DeliveryKey::from_host(&version.version_id,key).map_err(|_|Outcome::Unavailable)?);
        }
        let keys=Arc::new(DeliveryKeyRing::from_host(&config.active_version,versions).map_err(|_|Outcome::Unavailable)?);
        let owner=InvitationTaskOwner::new().map_err(|_|Outcome::Unavailable)?;
        Ok(Self { auth:auth.auth,tenants,keys,lease,owner,ledger,identity:auth.identity })
    }
    pub fn bound_to(&self, identity:&CheckedIdentity, tenants:&Arc<TenantAccess<IdentityMembership>>) -> bool {
        self.identity.same_checked_store(identity) && Arc::ptr_eq(&self.tenants,tenants)
    }
    pub async fn list(&self, tenant:&str)->Result<Vec<super::invitations::Invitation>,LocalLedgerError> { self.ledger.list(tenant).await }
    pub async fn lookup(&self, token:&str)->Result<super::invitations::Invitation,LocalLedgerError> { self.ledger.lookup(token).await }
    // Mutations must remain owned when an HTTP waiter is cancelled.  The
    // terminal value is carried by the same receipt used by create; the host
    // must drain this owner before releasing its lease.
    pub fn start_claim(self:&Arc<Self>, token:String)->Result<InvitationTaskReceipt,InvitationTransactionError> {
        let this=self.clone();
        self.owner.start_trusted(async move {
            Ok(Box::new(this.ledger.claim(&token).await) as Box<dyn Any+Send>)
        })
    }
    pub fn start_finish(self:&Arc<Self>, id:String)->Result<InvitationTaskReceipt,InvitationTransactionError> {
        let this=self.clone();
        self.owner.start_trusted(async move {
            Ok(Box::new(this.ledger.finish(&id).await) as Box<dyn Any+Send>)
        })
    }
    pub fn begin_shutdown(&self)->Result<better_auth::plugins::organization::InvitationDrainReceipt,InvitationTransactionError> {
        self.owner.begin_shutdown()
    }
    pub fn start(self: &Arc<Self>, headers: HeaderMap, tenant: String, key: String, email: String, role: String)
        -> Result<InvitationTaskReceipt, InvitationTransactionError> {
        let this = self.clone();
        self.owner.start_trusted(async move {
            let outcome = this.create(headers, tenant, key, email, role).await;
            Ok(Box::new(outcome) as Box<dyn Any + Send>)
        })
    }
    pub fn start_revoke(self:&Arc<Self>,headers:HeaderMap,tenant:String,id:String)->Result<InvitationTaskReceipt,InvitationTransactionError> {
        let this=self.clone();
        self.owner.start_trusted(async move {Ok(Box::new(this.revoke(headers,tenant,id).await) as Box<dyn Any+Send>)})
    }
    async fn revoke(&self,headers:HeaderMap,tenant:String,id:String)->RevokeOutcome {
        let _lease=self.lease.clone();
        if id.is_empty() || id.len()>512 || id.chars().any(char::is_control) {return RevokeOutcome::Denied;}
        let (principal,session_id)=match extract_bound_session(&self.auth,&headers).await {
            Ok(Some(v))=>v,Ok(None)=>return RevokeOutcome::Denied,Err(_)=>return RevokeOutcome::Unavailable,
        };
        let Ok(tenant_id)=TenantId::parse(&tenant) else {return RevokeOutcome::Denied;};
        let (grant,_)=match self.tenants.resolve(&principal,&tenant_id).await {
            Ok(v)=>v,Err(crate::tenant_access::AccessError::Denied)=>return RevokeOutcome::Denied,
            Err(crate::tenant_access::AccessError::Unavailable)=>return RevokeOutcome::Unavailable,
        };
        let member=match self.tenants.membership_id(&principal,&tenant_id).await {
            Ok(v)=>v,Err(crate::tenant_access::AccessError::Denied)=>return RevokeOutcome::Denied,
            Err(crate::tenant_access::AccessError::Unavailable)=>return RevokeOutcome::Unavailable,
        };
        // This pre-read supplies the framework ID for a typed prepared request;
        // the transaction checks the complete tenant/id/org/ID tuple again.
        let item=match self.ledger.list(&tenant).await {
            Ok(items)=>items.into_iter().find(|v|v.id==id),Err(_)=>return RevokeOutcome::Unavailable,
        };
        let Some(item)=item else {return RevokeOutcome::Denied;};
        if item.organization!=grant.org_id {return RevokeOutcome::Denied;}
        let mut forwarded=std::collections::HashMap::new();
        for name in [header::COOKIE,header::AUTHORIZATION,header::ORIGIN] {
            let mut values=headers.get_all(&name).iter();
            if let Some(value)=values.next() {
                if values.next().is_some() {return RevokeOutcome::Denied;}
                let Ok(value)=value.to_str() else {return RevokeOutcome::Denied;};
                forwarded.insert(name.as_str().to_owned(),value.to_owned());
            }
        }
        forwarded.insert("content-type".into(),"application/json".into());
        let Ok(body)=serde_json::to_vec(&serde_json::json!({"invitationId":item.framework_id.clone()})) else {return RevokeOutcome::Unavailable;};
        let request=AuthRequest::from_parts(HttpMethod::Post,"/organization/cancel-invitation".into(),forwarded,Some(body),None);
        let Ok(api)=OrganizationApi::from_context(self.auth.context()) else {return RevokeOutcome::Unavailable;};
        let prepared=match api.prepare_transactional_cancellation(&request).await {
            Ok(v)=>v,Err(AuthError::Unauthenticated)=>return RevokeOutcome::Denied,Err(_)=>return RevokeOutcome::Unavailable,
        };
        if !prepared.matches_authority(&principal,&session_id).unwrap_or(false) {return RevokeOutcome::Denied;}
        let framework=item.framework_id;let org=grant.org_id;let store=self.auth.store().clone();
        let result=store.invitation_transaction_boxed(Box::new(move |tx|Box::pin(async move {
            let session=session_id.into();let user=principal.into();let organization=org.into();let membership=member.into();
            let result=match tx.invite_revoke_target(&session,&user,&organization,&membership,&tenant,&id).await? {
                AtomicRevokeTarget::Pending(ref current) if current==&framework=>{
                    prepared.execute(tx).await?;
                    tx.invite_revoke_finish(&session,&user,&organization,&membership,&tenant,&id,&framework).await?;
                    RevokeOutcome::Revoked
                }
                AtomicRevokeTarget::Revoked(ref current) if current==&framework=>RevokeOutcome::Revoked,
                AtomicRevokeTarget::Missing=>RevokeOutcome::Denied,
                AtomicRevokeTarget::Busy=>RevokeOutcome::Conflict,
                _=>RevokeOutcome::Unavailable,
            };
            Ok(Box::new(RevokeDecision(result)) as Box<dyn Any+Send>)
        }))).await;
        match result {
            Ok(value)=>value.downcast::<RevokeDecision>().map(|v|v.0).unwrap_or(RevokeOutcome::Unknown),
            Err(InvitationTransactionError::UnknownCommit|InvitationTransactionError::RollbackUnknown)=>RevokeOutcome::Unknown,
            Err(InvitationTransactionError::Work(AuthError::Forbidden(_)|AuthError::Unauthenticated|AuthError::Unauthorized|AuthError::SessionNotFound))=>RevokeOutcome::Denied,
            Err(_)=>RevokeOutcome::Unavailable,
        }
    }
    #[cfg(feature="local-invitation-test")]
    fn diagnostic_error_kind(e:&AuthError)->&'static str {
        match e { AuthError::Config(_)=>"config",AuthError::Database(_)=>"database",AuthError::Internal(_)=>"internal",AuthError::Plugin{..}=>"plugin",AuthError::Forbidden(_)=>"forbidden",AuthError::Unauthorized=>"unauthorized",AuthError::Unauthenticated=>"unauthenticated",AuthError::NotImplemented(_)=>"not_implemented",AuthError::Validation(_)|AuthError::InvalidRequest(_)|AuthError::BadRequest(_)|AuthError::RequestValidation{..}|AuthError::FieldInput{..}=>"request",_=>"other" }
    }
    async fn create(&self, headers: HeaderMap, tenant: String, key: String, email: String, role: String) -> Outcome {
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=begin");
        let _lease = self.lease.clone();
        if key.is_empty() || key.len()>200 || key.chars().any(char::is_control)
            || email.len()<3 || email.len()>254 || !email.is_ascii() || email.bytes().any(|v| v.is_ascii_control() || v.is_ascii_whitespace())
            || !matches!(role.as_str(),"member"|"admin") { return Outcome::Denied; }
        let email = email.to_ascii_lowercase();
        let (principal,session_id) = match extract_bound_session(&self.auth,&headers).await {
            Ok(Some(value)) => value, Ok(None) => return Outcome::Denied,
            Err(_) => return Outcome::Unavailable,
        };
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=session_ok");
        let Ok(tenant_id) = TenantId::parse(&tenant) else { return Outcome::Denied; };
        let (grant,_) = match self.tenants.resolve(&principal,&tenant_id).await {
            Ok(value)=>value, Err(crate::tenant_access::AccessError::Denied)=>return Outcome::Denied,
            Err(crate::tenant_access::AccessError::Unavailable)=>return Outcome::Unavailable,
        };
        let membership = match self.tenants.membership_id(&principal,&tenant_id).await {
            Ok(value)=>value, Err(crate::tenant_access::AccessError::Denied)=>return Outcome::Denied,
            Err(crate::tenant_access::AccessError::Unavailable)=>return Outcome::Unavailable,
        };
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tenant_and_membership_ok");
        let organization = grant.org_id;
        let key_digest = Sha256::digest(key.as_bytes()).to_vec();
        let mut hash = Sha256::new();
        for part in [&tenant,&principal,&membership,&organization,&email,&role] {
            hash.update((part.len() as u64).to_be_bytes()); hash.update(part.as_bytes());
        }
        let fingerprint = hash.finalize().to_vec();
        let framework_id = uuid::Uuid::new_v4().to_string();
        let invitation_id = uuid::Uuid::new_v4().to_string();
        let mut forwarded = std::collections::HashMap::new();
        for name in [header::COOKIE,header::AUTHORIZATION,header::ORIGIN] {
            let mut values = headers.get_all(&name).iter();
            if let Some(value) = values.next() {
                if values.next().is_some() { return Outcome::Denied; }
                let Ok(value) = value.to_str() else { return Outcome::Denied; };
                forwarded.insert(name.as_str().to_owned(),value.to_owned());
            }
        }
        forwarded.insert("content-type".into(),"application/json".into());
        let Ok(body) = serde_json::to_vec(&serde_json::json!({"id":framework_id,"organizationId":organization,"email":email,"role":role})) else { return Outcome::Unavailable; };
        let request = AuthRequest::from_parts(HttpMethod::Post,"/organization/invite-member".into(),forwarded,Some(body),None);
        let Ok(api) = OrganizationApi::from_context(self.auth.context()) else { return Outcome::Unavailable; };
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=prepare_enter");
        let prepared = match api.prepare_transactional_invitation(&request).await {
            Ok(value) => value,
            Err(AuthError::Unauthenticated) => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=prepare_unauthenticated"); return Outcome::Denied; },
            Err(_e) => { #[cfg(feature="local-invitation-test")] {
                let reason = match &_e {
                    AuthError::Config(message) => match message.as_str() {
                        "Invitation request route mismatch" => "route",
                        "Virtual invitation session unsupported" => "virtual_session",
                        "Transactional invitation dynamic rbac unsupported" => "dynamic_rbac",
                        "Transactional invitation configured callbacks unsupported" => "configured_callbacks",
                        "Transactional invitation callback extension unsupported" => "callback_extension",
                        "Transactional invitation organization fields unsupported" => "organization_fields",
                        "Transactional invitation user session fields unsupported" => "user_session_fields",
                        "Invitation dispatcher unavailable" => "dispatcher_missing",
                        "Invitation endpoint callbacks unsupported" => "dispatcher_policy",
                        "Invitation transaction unsupported" => "store_binding",
                        _ => "other_config",
                    },
                    _ => "other_error",
                };
                eprintln!("local_create_phase=prepare_error kind={} reason={reason}",Self::diagnostic_error_kind(&_e));
            } return Outcome::Unavailable; },
        };
        if !prepared.matches_authority(&principal,&session_id).unwrap_or(false) { return Outcome::Denied; }
        #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=prepare_ok");
        let store = self.auth.store().clone(); let keys = self.keys.clone();
        let (tenant1,principal1,session1,org1,member1,key1,email1,role1) = (tenant.clone(),principal.clone(),session_id.clone(),organization.clone(),membership.clone(),key.clone(),email.clone(),role.clone());
        let (digest1,fp1) = (key_digest.clone(),fingerprint.clone());
        let result = store.invitation_transaction_boxed(Box::new(move |tx| Box::pin(async move {
            let session = session1.clone().into(); let user = principal1.clone().into();
            let org = org1.clone().into(); let member = member1.clone().into();
            #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tx_enter");
            match tx.invite_receipt_find(&session,&user,&org,&member,&tenant1,&digest1,&fp1).await.map_err(|e| { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=receipt_find_error kind={}",Self::diagnostic_error_kind(&e)); e })? {
                AtomicReceiptRead::Missing => {
                    #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=framework_enter");
                    let invitation = prepared.execute(tx).await.map_err(|e| { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=framework_error kind={}",Self::diagnostic_error_kind(&e)); e })?;
                    #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=framework_ok");
                    let fid = invitation.id.typed()?.clone();
                    let expires_ms = invitation.expires_at.typed()?.to_datetime()?.ok_or_else(|| AuthError::internal("Invalid invitation expiry"))?.timestamp_millis();
                    let mut random = Zeroizing::new([0u8;32]); OsRng.fill_bytes(random.as_mut());
                    let mut token = Zeroizing::new(String::with_capacity(69)); token.push_str("phi1_");
                    for byte in random.iter() { write!(&mut *token,"{byte:02x}").map_err(|_| AuthError::internal("Invitation unavailable"))?; }
                    let token_digest = Sha256::digest(token.as_bytes()).to_vec();
                    let context = Context { tenant:&tenant1, principal:&principal1, membership:&member1, request_key:&key1,
                        fingerprint:&fp1, invitation_id:&invitation_id, framework_id:&fid, expires:expires_ms };
                    let envelope = keys.seal(&context,&token).map_err(|_| AuthError::internal("Invitation unavailable"))?;
                    let receipt = AtomicInvitationReceipt { tenant:tenant1.clone(),principal:principal1.clone(),membership:member1.clone(),
                        organization:org1.clone(),request_key_digest:digest1.clone(),fingerprint:fp1.clone(), token_digest,
                        email:email1.clone(),role:role1.clone(),status:"pending".into(),framework_id:fid,invitation_id,
                        expires_ms,delivery_key_version:envelope.key_id,delivery_nonce:envelope.nonce.to_vec(),delivery_ciphertext:envelope.ciphertext };
                    tx.invite_receipt_insert(&session,&user,&org,&member,&receipt).await.map_err(|e| { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=receipt_insert_error kind={}",Self::diagnostic_error_kind(&e)); e })?;
                    #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=receipt_insert_ok");
                    Ok(Box::new(Decision(AtomicReceiptRead::Found(receipt))) as Box<dyn Any+Send>)
                }
                result => Ok(Box::new(Decision(result)) as Box<dyn Any+Send>),
            }
        }))).await;
        let initial = match result { Ok(value) => match value.downcast::<Decision>() { Ok(v)=>v.0, Err(_)=>return Outcome::Unknown },
            Err(InvitationTransactionError::UnknownCommit | InvitationTransactionError::RollbackUnknown)=>{ #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tx_unknown"); return Outcome::Unknown; },
            Err(InvitationTransactionError::Work(_e)) => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tx_work_error kind={}",Self::diagnostic_error_kind(&_e)); return Outcome::Unavailable; },
            Err(InvitationTransactionError::Unsupported) => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tx_unsupported"); return Outcome::Unavailable; },
            Err(_) => { #[cfg(feature="local-invitation-test")] eprintln!("local_create_phase=tx_other_error"); return Outcome::Unavailable; } };
        match initial { AtomicReceiptRead::Conflict=>return Outcome::Conflict, AtomicReceiptRead::Denied=>return Outcome::Denied,
            AtomicReceiptRead::Missing=>return Outcome::Unknown, AtomicReceiptRead::Found(_)=>{} }
        // Resolve before the final identity transaction: resolving the separate
        // mapping can wait, so it must not follow the final session/expiry
        // check and then release a token based on an earlier clock reading.
        match self.tenants.resolve(&principal,&tenant_id).await {
            Ok((current,_)) if current.org_id == organization => {},
            Ok(_) | Err(crate::tenant_access::AccessError::Denied) => return Outcome::Denied,
            Err(crate::tenant_access::AccessError::Unavailable) => return Outcome::Unavailable,
        }
        // Read the canonical receipt after commit and revalidate live authority;
        // a read or commit error never redispatches the framework operation.
        let (tenant2,principal2,session2,org2,member2)=(tenant.clone(),principal.clone(),session_id,organization.clone(),membership.clone());
        let (digest2,fp2)=(key_digest,fingerprint.clone());
        let read = store.invitation_transaction_boxed(Box::new(move |tx| Box::pin(async move {
            let result=tx.invite_receipt_find(&session2.into(),&principal2.into(),&org2.into(),&member2.into(),&tenant2,&digest2,&fp2).await?;
            Ok(Box::new(Decision(result)) as Box<dyn Any+Send>)
        }))).await;
        let receipt = match read { Ok(v)=>match v.downcast::<Decision>() { Ok(v)=>match v.0 {
            AtomicReceiptRead::Found(r)=>r, AtomicReceiptRead::Conflict=>return Outcome::Conflict,
            AtomicReceiptRead::Denied=>return Outcome::Denied, AtomicReceiptRead::Missing=>return Outcome::Unknown }, Err(_)=>return Outcome::Unknown }, Err(_)=>return Outcome::Unknown };
        // Mapping and identity are separate stores; this is a point-in-time
        // authorization, not a cross-store transaction or an arrival guarantee.
        let Ok(nonce) = <[u8;12]>::try_from(receipt.delivery_nonce.as_slice()) else { return Outcome::Unavailable; };
        let context=Context { tenant:&tenant,principal:&principal,membership:&membership,request_key:&key,fingerprint:&fingerprint,
            invitation_id:&receipt.invitation_id,framework_id:&receipt.framework_id,expires:receipt.expires_ms };
        let envelope=Envelope { key_id:receipt.delivery_key_version,nonce,ciphertext:receipt.delivery_ciphertext };
        match self.keys.open(&context,&envelope) {
            Ok(token) if Sha256::digest(token.as_bytes()).as_slice() == receipt.token_digest.as_slice() =>
                Outcome::Issued { invitation_id:receipt.invitation_id,email:receipt.email,role:receipt.role,token,expires_ms:receipt.expires_ms },
            _ => Outcome::Unavailable,
        }
    }
}
