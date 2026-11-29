//! Draft PG invitation creation intent. Requires independent catalog and ACL gate.
//! This module never exposes a connection or accepts arbitrary SQL.
use super::delivery_crypto::{Context as DeliveryContext, DeliveryKeyRing, Envelope};
use crate::identity::{
    CheckedIdentity, IdentityAuth, PgAuthenticatedSession, PgIdentityStore, PgSessionAuthority,
    SignupPolicy, build_auth_with_policy,
};
use axum::http::{HeaderMap, header};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value,
};
use better_auth::{prelude::HttpMethod, server_api::EndpointInput};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum JournalError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
    UnknownCommit,
}
pub(crate) enum Begin {
    Dispatch {
        permit: DispatchPermit,
    },
    Unknown {
        framework_id: String,
    },
    Issued {
        invitation_id: String,
        token: Zeroizing<String>,
        expires: i64,
    },
}
pub(crate) enum Reconciled {
    IssuedOnce {
        invitation_id: String,
        token: Zeroizing<String>,
        expires: i64,
    },
    AlreadyIssued {
        invitation_id: String,
        token: Zeroizing<String>,
        expires: i64,
    },
    Unknown,
}
/// Non-cloneable, same-store permit minted only after the intent commit.
/// Consuming it performs at most one fixed BetterAuth dispatch.
pub(crate) struct DispatchPermit {
    authority: PgSessionAuthority,
    trusted: IdentityAuth,
    framework_id: String,
    principal: String,
    session_id: String,
    organization: String,
    email: String,
    role: String,
}
impl DispatchPermit {
    pub(crate) fn dispatch_once<'a>(
        self,
        headers: &'a HeaderMap,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), JournalError>> + Send + 'a>> {
        Box::pin(async move {
        let verified = tokio::time::timeout(
            Duration::from_secs(10),
            self.authority.authenticate(headers),
        )
        .await
        .map_err(|_| JournalError::Unavailable)?
        .map_err(|_| JournalError::Unavailable)?
        .ok_or(JournalError::Denied)?;
        if verified.principal() != self.principal || verified.session_id() != self.session_id {
            return Err(JournalError::Denied);
        }
        let mut forwarded = std::collections::HashMap::new();
        for name in [header::COOKIE, header::AUTHORIZATION, header::ORIGIN] {
            let mut values = headers.get_all(&name).iter();
            if let Some(value) = values.next() {
                if values.next().is_some() {
                    return Err(JournalError::Invalid);
                }
                forwarded.insert(
                    name.as_str().to_owned(),
                    value
                        .to_str()
                        .map_err(|_| JournalError::Invalid)?
                        .to_owned(),
                );
            }
        }
        tokio::time::timeout(Duration::from_secs(30),self.trusted.call_endpoint(HttpMethod::Post,"/organization/invite-member",EndpointInput{
            headers:Some(forwarded),
            body:Some(serde_json::json!({"id":self.framework_id,"organizationId":self.organization,"email":self.email,"role":self.role})),
            ..Default::default()
        })).await.map_err(|_|JournalError::UnknownCommit)?.map_err(|_|JournalError::UnknownCommit)?;
        Ok(())
        })
    }
}
pub(crate) enum CreateResult {
    Issued {
        invitation_id: String,
        token: Zeroizing<String>,
        expires: i64,
    },
    Uncertain,
}
pub(crate) struct InvitationJournal {
    db: DatabaseConnection,
    identity: PgIdentityStore,
    keys: Arc<DeliveryKeyRing>,
    authority: PgSessionAuthority,
    trusted: IdentityAuth,
}
fn stmt(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
fn valid(s: &str, n: usize) -> bool {
    !s.is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
fn valid_email(s: &str) -> bool {
    (3..=254).contains(&s.len())
        && s.is_ascii()
        && s == s.to_ascii_lowercase()
        && s.contains('@')
        && !s
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}
fn fingerprint(parts: &[&str]) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"pharos-invite-create-v1\0");
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p.as_bytes())
    }
    h.finalize().to_vec()
}
impl InvitationJournal {
    pub(super) async fn open(
        authority: PgSessionAuthority,
        auth_config: better_auth::AuthConfig,
        keys: Arc<DeliveryKeyRing>,
    ) -> Result<Self, JournalError> {
        let identity = authority.checked_store();
        // Strict invitation-v2 catalog/ACL gate remains required before wiring.
        super::journal_catalog::validate(&identity).await?;
        let checked = CheckedIdentity::from(identity.clone());
        let trusted = build_auth_with_policy(auth_config, &checked, SignupPolicy::BootstrapOnly)
            .await
            .map_err(|_| JournalError::Unavailable)?;
        Ok(Self {
            db: identity.database(),
            identity,
            keys,
            authority,
            trusted,
        })
    }
    async fn authorize(
        &self,
        tx: &DatabaseTransaction,
        proof: &PgAuthenticatedSession,
        tenant: &str,
        org: &str,
        expected_member: &str,
    ) -> Result<(), JournalError> {
        if !proof.matches(&self.identity) {
            return Err(JournalError::Denied);
        }
        let session=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![proof.session_id().into(),proof.principal().into()])).await.map_err(|_|JournalError::Unavailable)?;
        if session.is_none() {
            return Err(JournalError::Denied);
        }
        let members=tx.query_all_raw(stmt("SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.into(),proof.principal().into()])).await.map_err(|_|JournalError::Unavailable)?;
        if members.len() != 1 {
            return Err(JournalError::Denied);
        }
        let id: String = members[0]
            .try_get("", "id")
            .map_err(|_| JournalError::Unavailable)?;
        let role: String = members[0]
            .try_get("", "role")
            .map_err(|_| JournalError::Unavailable)?;
        if id != expected_member
            || !role
                .split(',')
                .map(str::trim)
                .any(|x| x == "owner" || x == "admin")
        {
            return Err(JournalError::Denied);
        }
        let mapping=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_control.tenant_mappings WHERE tenant_id=$1 AND organization_id=$2",vec![tenant.into(),org.into()])).await.map_err(|_|JournalError::Unavailable)?;
        if mapping.is_none() {
            return Err(JournalError::Denied);
        }
        Ok(())
    }
    async fn post_lock_time_check(
        &self,
        tx: &DatabaseTransaction,
        proof: &PgAuthenticatedSession,
        framework: &str,
        expires: i64,
    ) -> Result<(), JournalError> {
        // Re-evaluate wall time only after every lock that can wait. Row locks
        // protect revocation, but cannot stop the clock.
        let row=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_identity.session s JOIN pharos_identity.invitation f ON f.id=$3 WHERE s.id=$1 AND s.\"userId\"=$2 AND s.\"expiresAt\">clock_timestamp() AND f.status='pending' AND f.\"expiresAt\">clock_timestamp() AND to_timestamp($4)>clock_timestamp()",vec![proof.session_id().into(),proof.principal().into(),framework.into(),expires.into()])).await.map_err(|_|JournalError::Unavailable)?;
        if row.is_none() {
            return Err(JournalError::Denied);
        }
        Ok(())
    }
    async fn open_delivery(
        &self,
        tx: &DatabaseTransaction,
        proof: &PgAuthenticatedSession,
        tenant: &str,
        principal: &str,
        member: &str,
        key: &str,
        fp: &[u8],
        id: &str,
        framework: &str,
    ) -> Result<(Zeroizing<String>, i64), JournalError> {
        let row=tx.query_one_raw(stmt("SELECT d.key_id,d.nonce,d.ciphertext,d.expires FROM pharos_invitations.token_deliveries d JOIN pharos_invitations.invitations i ON i.id=$4 JOIN pharos_identity.invitation f ON f.id=i.framework_id WHERE d.tenant=$1 AND d.principal=$2 AND d.request_key=$3 AND i.tenant=$1 AND i.framework_id=$5 AND i.status='pending' AND f.status='pending' AND d.expires=i.expires AND d.expires>=floor(extract(epoch FROM clock_timestamp()))::bigint AND f.\"expiresAt\">=clock_timestamp() FOR SHARE OF d,i,f",vec![tenant.into(),principal.into(),key.into(),id.into(),framework.into()])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Denied)?;
        let nonce: Vec<u8> = row
            .try_get("", "nonce")
            .map_err(|_| JournalError::Unavailable)?;
        let envelope = Envelope {
            key_id: row
                .try_get("", "key_id")
                .map_err(|_| JournalError::Unavailable)?,
            nonce: nonce.try_into().map_err(|_| JournalError::Unavailable)?,
            ciphertext: row
                .try_get("", "ciphertext")
                .map_err(|_| JournalError::Unavailable)?,
        };
        let expires: i64 = row
            .try_get("", "expires")
            .map_err(|_| JournalError::Unavailable)?;
        self.post_lock_time_check(tx, proof, framework, expires)
            .await?;
        let context = DeliveryContext {
            tenant,
            principal,
            membership: member,
            request_key: key,
            fingerprint: fp,
            invitation_id: id,
            framework_id: framework,
            expires,
        };
        let token = self
            .keys
            .open(&context, &envelope)
            .map_err(|_| JournalError::Unavailable)?;
        Ok((token, expires))
    }
    /// This fixed adapter never resends an unknown framework operation.
    pub(crate) async fn create_or_replay(
        &self,
        proof: &PgAuthenticatedSession,
        headers: &HeaderMap,
        tenant: &str,
        org: &str,
        member: &str,
        key: &str,
        email: &str,
        role: &str,
    ) -> Result<CreateResult, JournalError> {
        match self
            .begin(proof, tenant, org, member, key, email, role)
            .await?
        {
            Begin::Issued {
                invitation_id,
                token,
                expires,
            } => {
                return Ok(CreateResult::Issued {
                    invitation_id,
                    token,
                    expires,
                });
            }
            Begin::Unknown { .. } => {}
            Begin::Dispatch { permit } => match permit.dispatch_once(headers).await {
                Ok(()) | Err(JournalError::UnknownCommit) => {}
                Err(e) => return Err(e),
            },
        }
        match self
            .reconcile(proof, tenant, org, member, key, email, role)
            .await?
        {
            Reconciled::IssuedOnce {
                invitation_id,
                token,
                expires,
            }
            | Reconciled::AlreadyIssued {
                invitation_id,
                token,
                expires,
            } => Ok(CreateResult::Issued {
                invitation_id,
                token,
                expires,
            }),
            Reconciled::Unknown => Ok(CreateResult::Uncertain),
        }
    }
    /// The unknown fence commits before any framework dispatch. Only the caller
    /// receiving Dispatch is allowed to send the single external request.
    pub(crate) async fn begin(
        &self,
        proof: &PgAuthenticatedSession,
        tenant: &str,
        org: &str,
        member: &str,
        key: &str,
        email: &str,
        role: &str,
    ) -> Result<Begin, JournalError> {
        if ![tenant, org, member].iter().all(|s| valid(s, 512))
            || !valid(key, 200)
            || !valid_email(email)
            || !matches!(role, "member" | "admin")
        {
            return Err(JournalError::Invalid);
        }
        let fp = fingerprint(&[tenant, org, proof.principal(), member, email, role]);
        let tx = tokio::time::timeout(Duration::from_secs(10), self.db.begin())
            .await
            .map_err(|_| JournalError::Unavailable)?
            .map_err(|_| JournalError::Unavailable)?;
        let work=tokio::time::timeout(Duration::from_secs(30),async {
   tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|JournalError::Unavailable)?;
   self.authorize(&tx,proof,tenant,org,member).await?;
   let id=format!("phi-framework-{}",uuid::Uuid::new_v4().simple());
   let inserted=tx.query_one_raw(stmt("INSERT INTO pharos_invitations.create_intents(tenant,principal,membership,request_key,fingerprint,organization,email,role,framework_id,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'unknown') ON CONFLICT DO NOTHING RETURNING framework_id",vec![tenant.into(),proof.principal().into(),member.into(),key.into(),fp.clone().into(),org.into(),email.into(),role.into(),id.clone().into()])).await.map_err(|_|JournalError::Unavailable)?;
   if inserted.is_some(){return Ok(Begin::Dispatch{permit:DispatchPermit{authority:self.authority.clone(),trusted:self.trusted.clone(),framework_id:id,principal:proof.principal().to_owned(),session_id:proof.session_id().to_owned(),organization:org.to_owned(),email:email.to_owned(),role:role.to_owned()}})}
   let row=tx.query_one_raw(stmt("SELECT fingerprint,framework_id,state,invitation_id FROM pharos_invitations.create_intents WHERE tenant=$1 AND principal=$2 AND request_key=$3",vec![tenant.into(),proof.principal().into(),key.into()])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?;
   let old:Vec<u8>=row.try_get("","fingerprint").map_err(|_|JournalError::Unavailable)?;if old!=fp{return Err(JournalError::Conflict)}
   let state:String=row.try_get("","state").map_err(|_|JournalError::Unavailable)?;
   match state.as_str(){"unknown"=>Ok(Begin::Unknown{framework_id:row.try_get("","framework_id").map_err(|_|JournalError::Unavailable)?}),"issued"=>{let id:String=row.try_get("","invitation_id").map_err(|_|JournalError::Unavailable)?;let framework:String=row.try_get("","framework_id").map_err(|_|JournalError::Unavailable)?;let (token,expires)=self.open_delivery(&tx,proof,tenant,proof.principal(),member,key,&fp,&id,&framework).await?;Ok(Begin::Issued{invitation_id:id,token,expires})},_=>Err(JournalError::Unavailable)}
  }).await.unwrap_or(Err(JournalError::Unavailable));
        match work {
            Ok(value) => {
                tokio::time::timeout(Duration::from_secs(15), tx.commit())
                    .await
                    .map_err(|_| JournalError::UnknownCommit)?
                    .map_err(|_| JournalError::UnknownCommit)?;
                Ok(value)
            }
            Err(e) => {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(5), tx.rollback()).await,
                    Ok(Ok(()))
                ) {
                    return Err(JournalError::Unavailable);
                }
                Err(e)
            }
        }
    }
    /// Observe exactly the preissued framework ID. Absence remains unknown: the
    /// original framework request might still be in flight, so it is never resent.
    /// The bearer token is returned only by the transaction which inserts its
    /// digest and protected delivery. A lost acknowledgement recovers the same token.
    pub(crate) async fn reconcile(
        &self,
        proof: &PgAuthenticatedSession,
        tenant: &str,
        org: &str,
        member: &str,
        key: &str,
        email: &str,
        role: &str,
    ) -> Result<Reconciled, JournalError> {
        if ![tenant, org, member].iter().all(|s| valid(s, 512))
            || !valid(key, 200)
            || !valid_email(email)
            || !matches!(role, "member" | "admin")
        {
            return Err(JournalError::Invalid);
        }
        let fp = fingerprint(&[tenant, org, proof.principal(), member, email, role]);
        let tx = tokio::time::timeout(Duration::from_secs(10), self.db.begin())
            .await
            .map_err(|_| JournalError::Unavailable)?
            .map_err(|_| JournalError::Unavailable)?;
        let work=tokio::time::timeout(Duration::from_secs(30),async {
   tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|JournalError::Unavailable)?;
   self.authorize(&tx,proof,tenant,org,member).await?;
   let row=tx.query_one_raw(stmt("SELECT fingerprint,framework_id,state,invitation_id FROM pharos_invitations.create_intents WHERE tenant=$1 AND principal=$2 AND membership=$3 AND request_key=$4 FOR UPDATE",vec![tenant.into(),proof.principal().into(),member.into(),key.into()])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Denied)?;
   let old:Vec<u8>=row.try_get("","fingerprint").map_err(|_|JournalError::Unavailable)?;if old!=fp{return Err(JournalError::Conflict)}
   let state:String=row.try_get("","state").map_err(|_|JournalError::Unavailable)?;
   if state=="issued" {let id:String=row.try_get("","invitation_id").map_err(|_|JournalError::Unavailable)?;let framework:String=row.try_get("","framework_id").map_err(|_|JournalError::Unavailable)?;let (token,expires)=self.open_delivery(&tx,proof,tenant,proof.principal(),member,key,&fp,&id,&framework).await?;return Ok(Reconciled::AlreadyIssued{invitation_id:id,token,expires})}
   if state!="unknown" {return Err(JournalError::Unavailable)}
   let framework:String=row.try_get("","framework_id").map_err(|_|JournalError::Unavailable)?;
   let invitation=tx.query_one_raw(stmt(r#"SELECT "organizationId" AS org,email,role,status,"inviterId" AS inviter,floor(extract(epoch FROM "expiresAt"))::bigint AS expires FROM pharos_identity.invitation WHERE id=$1 FOR SHARE"#,vec![framework.clone().into()])).await.map_err(|_|JournalError::Unavailable)?;
   let Some(invitation)=invitation else {return Ok(Reconciled::Unknown)};
   let actual_org:String=invitation.try_get("","org").map_err(|_|JournalError::Unavailable)?;let actual_email:String=invitation.try_get("","email").map_err(|_|JournalError::Unavailable)?;let actual_role:Option<String>=invitation.try_get("","role").map_err(|_|JournalError::Unavailable)?;let status:String=invitation.try_get("","status").map_err(|_|JournalError::Unavailable)?;let inviter:String=invitation.try_get("","inviter").map_err(|_|JournalError::Unavailable)?;let expires:i64=invitation.try_get("","expires").map_err(|_|JournalError::Unavailable)?;
   if actual_org!=org||actual_email!=email||actual_role.as_deref()!=Some(role)||status!="pending"||inviter!=proof.principal(){return Err(JournalError::Conflict)}
   tx.execute_raw(stmt("INSERT INTO pharos_invitations.tenant_quota_guard(tenant) VALUES($1) ON CONFLICT DO NOTHING",vec![tenant.into()])).await.map_err(|_|JournalError::Unavailable)?;
   tx.query_one_raw(stmt("SELECT tenant FROM pharos_invitations.tenant_quota_guard WHERE tenant=$1 FOR UPDATE",vec![tenant.into()])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?;
   let clock:i64=tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now",vec![])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?.try_get("","now").map_err(|_|JournalError::Unavailable)?;
   if expires<clock{return Err(JournalError::Conflict)}
   let count:i64=tx.query_one_raw(stmt("SELECT count(*)::bigint AS n FROM pharos_invitations.invitations WHERE tenant=$1 AND status IN ('pending','processing') AND expires >= $2",vec![tenant.into(),clock.into()])).await.map_err(|_|JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?.try_get("","n").map_err(|_|JournalError::Unavailable)?;if count>=100{return Err(JournalError::Conflict)}
   let duplicate=tx.query_one_raw(stmt("SELECT id FROM pharos_invitations.invitations WHERE framework_id=$1 LIMIT 1",vec![framework.clone().into()])).await.map_err(|_|JournalError::Unavailable)?;if duplicate.is_some(){return Err(JournalError::Conflict)}
   self.post_lock_time_check(&tx,proof,&framework,expires).await?;
   let mut random=Zeroizing::new([0u8;32]);OsRng.fill_bytes(random.as_mut());let mut token=Zeroizing::new(String::with_capacity(69));token.push_str("phi1_");use std::fmt::Write as _;for byte in random.iter(){write!(&mut *token,"{byte:02x}").map_err(|_|JournalError::Unavailable)?;}let digest=Sha256::digest(token.as_bytes()).to_vec();let id=format!("invite-{}",uuid::Uuid::new_v4().simple());
   let context=DeliveryContext{tenant,principal:proof.principal(),membership:member,request_key:key,fingerprint:&fp,invitation_id:&id,framework_id:&framework,expires};
   let envelope=self.keys.seal(&context,&token).map_err(|_|JournalError::Unavailable)?;
   tx.execute_raw(stmt("INSERT INTO pharos_invitations.invitations(id,token_digest,tenant,organization,email,role,framework_id,expires,status) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'pending')",vec![id.clone().into(),digest.into(),tenant.into(),org.into(),email.into(),role.into(),framework.clone().into(),expires.into()])).await.map_err(|_|JournalError::Unavailable)?;
   tx.execute_raw(stmt("INSERT INTO pharos_invitations.token_deliveries(tenant,principal,request_key,key_id,nonce,ciphertext,expires) VALUES($1,$2,$3,$4,$5,$6,$7)",vec![tenant.into(),proof.principal().into(),key.into(),envelope.key_id.into(),envelope.nonce.to_vec().into(),envelope.ciphertext.into(),expires.into()])).await.map_err(|_|JournalError::Unavailable)?;
   let updated=tx.execute_raw(stmt("UPDATE pharos_invitations.create_intents SET state='issued',invitation_id=$5 WHERE tenant=$1 AND principal=$2 AND membership=$3 AND request_key=$4 AND state='unknown'",vec![tenant.into(),proof.principal().into(),member.into(),key.into(),id.clone().into()])).await.map_err(|_|JournalError::Unavailable)?;if updated.rows_affected()!=1{return Err(JournalError::Unavailable)}
   Ok(Reconciled::IssuedOnce{invitation_id:id,token,expires})
  }).await.unwrap_or(Err(JournalError::Unavailable));
        match work {
            Ok(value) => {
                tokio::time::timeout(Duration::from_secs(15), tx.commit())
                    .await
                    .map_err(|_| JournalError::UnknownCommit)?
                    .map_err(|_| JournalError::UnknownCommit)?;
                Ok(value)
            }
            Err(e) => {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(5), tx.rollback()).await,
                    Ok(Ok(()))
                ) {
                    return Err(JournalError::Unavailable);
                }
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn length_delimited_fingerprint_changes_on_scope_role_and_rejoin() {
        let base = fingerprint(&[
            "tenant-a",
            "org-a",
            "principal-a",
            "member-old",
            "a@fixture.invalid",
            "member",
        ]);
        for changed in [
            [
                "tenant-b",
                "org-a",
                "principal-a",
                "member-old",
                "a@fixture.invalid",
                "member",
            ],
            [
                "tenant-a",
                "org-b",
                "principal-a",
                "member-old",
                "a@fixture.invalid",
                "member",
            ],
            [
                "tenant-a",
                "org-a",
                "principal-a",
                "member-new",
                "a@fixture.invalid",
                "member",
            ],
            [
                "tenant-a",
                "org-a",
                "principal-a",
                "member-old",
                "b@fixture.invalid",
                "member",
            ],
            [
                "tenant-a",
                "org-a",
                "principal-a",
                "member-old",
                "a@fixture.invalid",
                "admin",
            ],
        ] {
            assert_ne!(base, fingerprint(&changed));
        }
        assert_ne!(fingerprint(&["a", "bc"]), fingerprint(&["ab", "c"]));
    }
}
