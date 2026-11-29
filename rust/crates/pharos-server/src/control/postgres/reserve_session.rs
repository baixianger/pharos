//! Candidate child module of control::postgres; requires the binding field in
//! integration.patch. Does not expose raw identity/pool or accept caller principal.
use super::*;
use crate::identity::{PgAuthenticatedSession, PgIdentityStore};

#[derive(Debug)]
pub enum SessionReservationError {
    Control(E),
    UnknownCommit,
}
impl From<E> for SessionReservationError {
    fn from(value: E) -> Self {
        Self::Control(value)
    }
}

pub struct SessionReservation {
    pub mapping: ControlMapping,
    pub membership_id: String,
}
impl PgControlStore {
    pub async fn reserve_org_session(
        &self,
        checked: &PgIdentityStore,
        proof: &PgAuthenticatedSession,
        org: &str,
        key: &str,
    ) -> std::result::Result<SessionReservation, SessionReservationError> {
        if !proof.matches(checked)
            || !std::sync::Arc::ptr_eq(&self.identity_binding, &checked.identity_binding())
        {
            return Err(E::Denied.into());
        }
        if !valid_input(org, 512) || !valid_input(key, 200) {
            return Err(E::Invalid.into());
        }
        let principal = proof.principal();
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome=bounded(async {
   exec(&tx,"SET LOCAL idle_in_transaction_session_timeout = '15s'").await?;
   let expected=(self.database.clone(),self.owner.clone(),self.app.clone(),self.nonce.clone());
   if identity(&tx).await?!=expected||current_role(&tx).await?!=self.app{return Err(E::UnsupportedSchema)}
   manifest(&tx,&expected).await?;
   let session=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![proof.session_id().into(),principal.into()])).await.map_err(|_|E::Unavailable)?;
   if session.is_none(){return Err(E::Denied)}
   let member=self.membership(&tx,principal,org,true).await?;
   tx.execute_raw(stmt("INSERT INTO pharos_control.mapping_receipts(principal_id,request_key,membership_id,organization_id) VALUES ($1,$2,$3,$4) ON CONFLICT (principal_id,request_key) DO NOTHING",vec![principal.into(),key.into(),member.clone().into(),org.into()])).await.map_err(|_|E::Unavailable)?;
   let r=tx.query_one_raw(stmt("SELECT membership_id,organization_id FROM pharos_control.mapping_receipts WHERE principal_id=$1 AND request_key=$2",vec![principal.into(),key.into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?;
   let old_member:String=r.try_get("","membership_id").map_err(|_|E::Unavailable)?;let old_org:String=r.try_get("","organization_id").map_err(|_|E::Unavailable)?;
   if old_member!=member || old_org!=org{return Err(E::Conflict)}
   let candidate=format!("tenant-{}",uuid::Uuid::new_v4().simple());
   tx.execute_raw(stmt("INSERT INTO pharos_control.tenant_mappings(organization_id,tenant_id) VALUES($1,$2) ON CONFLICT (organization_id) DO NOTHING",vec![org.into(),candidate.into()])).await.map_err(|_|E::Unavailable)?;
   let r=tx.query_one_raw(stmt("SELECT tenant_id FROM pharos_control.tenant_mappings WHERE organization_id=$1",vec![org.into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?;
   let tenant:String=r.try_get("","tenant_id").map_err(|_|E::Unavailable)?;
   Ok(SessionReservation{mapping:ControlMapping{organization_id:org.into(),tenant_id:TenantId::parse(&tenant).map_err(|_|E::UnsupportedSchema)?},membership_id:member})
  }).await;
        match outcome {
            Ok(value) => {
                match tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit()).await {
                    Ok(Ok(())) => Ok(value),
                    _ => Err(SessionReservationError::UnknownCommit),
                }
            }
            Err(error) => {
                if rollback(tx).await.is_err() {
                    Err(E::Unavailable.into())
                } else {
                    Err(error.into())
                }
            }
        }
    }
}
