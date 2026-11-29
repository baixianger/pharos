//! Fixed SQLite receipt persistence on the same invitation transaction.
//! Not enabled: schema migration and the authoritative local acceptance path remain open.
use super::{SeaOrmTransaction, map_db_err};
use crate::schema::{AuthSchema, SeaOrmAccountModel, SeaOrmSessionModel, SeaOrmUserModel};
use better_auth_core::{AuthError, AuthResult, FieldValue, store::{AtomicInvitationReceipt, AtomicReceiptRead, AtomicRevokeTarget, AuthTransaction}};
use sea_orm::{ConnectionTrait, DbBackend, Statement};

fn bounded(s: &str, max: usize) -> bool { !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control) }
fn bad() -> AuthError { AuthError::config("Invalid atomic invitation receipt") }
impl<S, O: crate::SeaOrmOrganizationSchema, P: crate::SeaOrmPluginSchema> SeaOrmTransaction<S,O,P>
where S: AuthSchema, S::User: SeaOrmUserModel, S::Account: SeaOrmAccountModel,
      S::Session: SeaOrmSessionModel, S::Verification: crate::schema::SeaOrmVerificationModel {
    fn local_receipt_allowed(&self) -> AuthResult<()> {
        if !self.invitation_mode || self.tx.get_database_backend() != DbBackend::Sqlite {
            return Err(AuthError::config("Atomic invitation receipt unsupported"));
        }
        Ok(())
    }
    async fn local_receipt_tables(&self)->AuthResult<()> {
        self.local_receipt_allowed()?;
        let sql="SELECT (SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('pharos_invitation_receipts','pharos_legacy_invitations'))=2 AND NOT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name IN ('pharos_invitation_receipts','pharos_legacy_invitations')) AS valid";
        let row=self.tx.query_one_raw(Statement::from_string(DbBackend::Sqlite,sql.to_owned())).await.map_err(map_db_err)?.ok_or_else(bad)?;
        if row.try_get::<i64>("","valid").map_err(map_db_err)?!=1 {return Err(bad());}
        Ok(())
    }
    pub(super) async fn local_receipt_find(&self, session: &FieldValue, user: &FieldValue,
        organization: &FieldValue, membership: &FieldValue, tenant: &str, key: &[u8],
        fingerprint: &[u8]) -> AuthResult<AtomicReceiptRead> {
        self.local_receipt_tables().await?;
        if !bounded(tenant,512) || key.len()!=32 || fingerprint.len()!=32 { return Err(bad()); }
        self.invite_lock_authority(session,user,organization,membership).await?;
        let principal = user.as_str().ok_or_else(bad)?;
        let sql = "SELECT tenant,principal,membership,organization,request_key_digest,fingerprint,token_digest,email,role,status,framework_id,invitation_id,expires_ms,delivery_key_version,delivery_nonce,delivery_ciphertext FROM pharos_invitation_receipts WHERE tenant=?1 AND principal=?2 AND request_key_digest=?3";
        let row = self.tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite, sql,
            vec![tenant.to_owned().into(),principal.to_owned().into(),key.to_vec().into()])).await.map_err(map_db_err)?;
        let Some(row) = row else { return Ok(AtomicReceiptRead::Missing); };
        macro_rules! value { ($name:literal) => { row.try_get("",$name).map_err(map_db_err)? }; }
        let receipt = AtomicInvitationReceipt { tenant:value!("tenant"), principal:value!("principal"),
            membership:value!("membership"), organization:value!("organization"), request_key_digest:value!("request_key_digest"),
            fingerprint:value!("fingerprint"), token_digest:value!("token_digest"), email:value!("email"), role:value!("role"),
            status:value!("status"), framework_id:value!("framework_id"), invitation_id:value!("invitation_id"),
            expires_ms:value!("expires_ms"), delivery_key_version:value!("delivery_key_version"),
            delivery_nonce:value!("delivery_nonce"), delivery_ciphertext:value!("delivery_ciphertext") };
        if membership.as_str() != Some(receipt.membership.as_str()) || organization.as_str()!=Some(receipt.organization.as_str()) || receipt.status!="pending" {
            return Ok(AtomicReceiptRead::Denied);
        }
        if receipt.fingerprint != fingerprint { return Ok(AtomicReceiptRead::Conflict); }
        self.invite_lock_authority(session,user,organization,membership).await?;
        let valid = self.tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "SELECT EXISTS (SELECT 1 FROM invitation WHERE id=?1 AND \"organizationId\"=?2 AND \"inviterId\"=?3 AND status='pending' AND email=?6 AND role=?7 AND julianday(\"expiresAt\")>julianday('now') AND abs(?4-CAST((julianday(\"expiresAt\")-2440587.5)*86400000 AS INTEGER))<=1 AND ?4>CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+1 AND EXISTS (SELECT 1 FROM session WHERE id=?5 AND \"userId\"=?3 AND julianday(\"expiresAt\")>julianday('now'))) AS valid",
            vec![receipt.framework_id.clone().into(),receipt.organization.clone().into(),receipt.principal.clone().into(),receipt.expires_ms.into(),session.as_str().ok_or_else(bad)?.to_owned().into(),receipt.email.clone().into(),receipt.role.clone().into()])).await.map_err(map_db_err)?.ok_or_else(bad)?;
        let valid: i64 = valid.try_get("","valid").map_err(map_db_err)?;
        if valid!=1 { return Ok(AtomicReceiptRead::Denied); }
        Ok(AtomicReceiptRead::Found(receipt))
    }
    pub(super) async fn local_receipt_insert(&self, session: &FieldValue, user: &FieldValue,
        organization: &FieldValue, membership: &FieldValue, receipt: &AtomicInvitationReceipt) -> AuthResult<()> {
        self.local_receipt_tables().await?;
        if user.as_str()!=Some(receipt.principal.as_str()) || organization.as_str()!=Some(receipt.organization.as_str())
            || membership.as_str()!=Some(receipt.membership.as_str()) || !bounded(&receipt.tenant,512)
            || !bounded(&receipt.framework_id,512) || !bounded(&receipt.invitation_id,512)
            || !bounded(&receipt.delivery_key_version,200) || receipt.request_key_digest.len()!=32
            || receipt.fingerprint.len()!=32 || receipt.token_digest.len()!=32 || receipt.delivery_nonce.len()!=12
            || !(16..=1024).contains(&receipt.delivery_ciphertext.len()) || receipt.status!="pending"
            || !matches!(receipt.role.as_str(),"member"|"admin") || !bounded(&receipt.email,254) || receipt.expires_ms<=0 { return Err(bad()); }
        self.invite_lock_authority(session,user,organization,membership).await?;
        let query = "INSERT INTO pharos_invitation_receipts (tenant,principal,request_key_digest,membership,organization,fingerprint,token_digest,email,role,status,framework_id,invitation_id,expires_ms,delivery_key_version,delivery_nonce,delivery_ciphertext) SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16 WHERE EXISTS (SELECT 1 FROM invitation WHERE id=?11 AND \"organizationId\"=?5 AND \"inviterId\"=?2 AND email=?8 AND role=?9 AND status='pending' AND julianday(\"expiresAt\")>julianday('now') AND abs(?13-CAST((julianday(\"expiresAt\")-2440587.5)*86400000 AS INTEGER))<=1 AND ?13>CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+1) AND NOT EXISTS (SELECT 1 FROM pharos_legacy_invitations WHERE token_digest=?7 OR id=?12)";
        let result = self.tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,query,vec![
            receipt.tenant.clone().into(), receipt.principal.clone().into(), receipt.request_key_digest.clone().into(),
            receipt.membership.clone().into(), receipt.organization.clone().into(), receipt.fingerprint.clone().into(),
            receipt.token_digest.clone().into(), receipt.email.clone().into(), receipt.role.clone().into(), receipt.status.clone().into(),
            receipt.framework_id.clone().into(), receipt.invitation_id.clone().into(), receipt.expires_ms.into(),
            receipt.delivery_key_version.clone().into(), receipt.delivery_nonce.clone().into(), receipt.delivery_ciphertext.clone().into()
        ])).await.map_err(map_db_err)?;
        if result.rows_affected()!=1 { return Err(bad()); }
        match self.local_receipt_find(session,user,organization,membership,&receipt.tenant,
            &receipt.request_key_digest,&receipt.fingerprint).await? {
            AtomicReceiptRead::Found(_) => Ok(()),
            _ => Err(bad()),
        }
    }
    pub(super) async fn local_revoke_target(&self,session:&FieldValue,user:&FieldValue,organization:&FieldValue,
        membership:&FieldValue,tenant:&str,id:&str)->AuthResult<AtomicRevokeTarget> {
        self.local_receipt_tables().await?;
        if !bounded(tenant,512) || !bounded(id,512) {return Err(bad());}
        self.invite_lock_authority(session,user,organization,membership).await?;
        let sql="SELECT organization,framework_id,status FROM pharos_invitation_receipts WHERE tenant=?1 AND invitation_id=?2 UNION ALL SELECT organization,framework_id,status FROM pharos_legacy_invitations WHERE tenant=?1 AND id=?2 LIMIT 2";
        let rows=self.tx.query_all_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,vec![tenant.to_owned().into(),id.to_owned().into()])).await.map_err(map_db_err)?;
        if rows.len()>1 {return Err(bad());}
        let Some(row)=rows.first() else {return Ok(AtomicRevokeTarget::Missing);};
        let org:String=row.try_get("","organization").map_err(map_db_err)?;
        if organization.as_str()!=Some(org.as_str()) {return Ok(AtomicRevokeTarget::Missing);}
        let framework:String=row.try_get("","framework_id").map_err(map_db_err)?;
        if !bounded(&framework,512) {return Err(bad());}
        let status:String=row.try_get("","status").map_err(map_db_err)?;
        if status=="revoked" {
            let canceled=self.tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
                "SELECT EXISTS(SELECT 1 FROM invitation WHERE id=?1 AND \"organizationId\"=?2 AND status='canceled') AS ok",
                vec![framework.clone().into(),org.into()])).await.map_err(map_db_err)?.ok_or_else(bad)?;
            if canceled.try_get::<i64>("","ok").map_err(map_db_err)?!=1 {return Err(bad());}
            self.invite_lock_authority(session,user,organization,membership).await?;
            return Ok(AtomicRevokeTarget::Revoked(framework));
        }
        match status.as_str() {"pending"=>Ok(AtomicRevokeTarget::Pending(framework)),"processing"|"accepted"=>Ok(AtomicRevokeTarget::Busy),_=>Err(bad())}
    }
    pub(super) async fn local_revoke_finish(&self,session:&FieldValue,user:&FieldValue,organization:&FieldValue,
        membership:&FieldValue,tenant:&str,id:&str,framework:&str)->AuthResult<()> {
        match self.local_revoke_target(session,user,organization,membership,tenant,id).await? {
            AtomicRevokeTarget::Pending(value) if value==framework=>{},_=>return Err(bad()),
        }
        let org=organization.as_str().ok_or_else(bad)?;
        let canceled=self.tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "SELECT EXISTS(SELECT 1 FROM invitation WHERE id=?1 AND \"organizationId\"=?2 AND status='canceled') AS ok",
            vec![framework.to_owned().into(),org.to_owned().into()])).await.map_err(map_db_err)?.ok_or_else(bad)?;
        if canceled.try_get::<i64>("","ok").map_err(map_db_err)?!=1 {return Err(bad());}
        let params=||vec![tenant.to_owned().into(),id.to_owned().into(),framework.to_owned().into(),org.to_owned().into()];
        let mut changed=0;
        for sql in ["UPDATE pharos_invitation_receipts SET status='revoked' WHERE tenant=?1 AND invitation_id=?2 AND framework_id=?3 AND organization=?4 AND status='pending'",
            "UPDATE pharos_legacy_invitations SET status='revoked' WHERE tenant=?1 AND id=?2 AND framework_id=?3 AND organization=?4 AND status='pending'"] {
            changed+=self.tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,sql,params())).await.map_err(map_db_err)?.rows_affected();
        }
        if changed!=1 {return Err(bad());}
        self.invite_lock_authority(session,user,organization,membership).await?;
        Ok(())
    }
}
