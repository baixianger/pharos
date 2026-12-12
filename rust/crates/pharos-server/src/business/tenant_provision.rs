//! Candidate private PG provisioning transaction, not wired or catalog-approved.
use super::store::{Error, Result, stmt};
use crate::{
    TenantId,
    control::PgControlStore,
    identity::{PgAuthenticatedSession, PgIdentityStore},
};
use better_auth::seaorm::sea_orm::{ConnectionTrait, TransactionTrait};
use std::time::Duration;

/// Reservation is a separate idempotent commit. A later retry repairs the
/// missing lifecycle row; it never treats reservation alone as readiness.
pub(crate) async fn provision(
    identity: &PgIdentityStore,
    proof: &PgAuthenticatedSession,
    org: &str,
    key: &str,
) -> Result<TenantId> {
    if !proof.matches(identity) {
        return Err(Error::Denied);
    }
    let expected = crate::control::initializer::checked_identity(identity)
        .await
        .map_err(|_| Error::Unavailable)?;
    let db = identity.database();
    // Exact v7 catalog with a separately reviewed insert-only lifecycle ACL is
    // mandatory; v7 physical catalog and ACL are not yet independently measured.
    super::store::business_v7_measured_gate()?;
    super::catalog::validate(&db, &expected.1, &expected.2).await?;
    let control = PgControlStore::open(identity)
        .await
        .map_err(|_| Error::Unavailable)?;
    let reservation = control
        .reserve_org_session(identity, proof, org, key)
        .await
        .map_err(|e| match e {
            crate::control::SessionReservationError::Control(
                crate::control::ControlError::Denied,
            ) => Error::Denied,
            crate::control::SessionReservationError::Control(
                crate::control::ControlError::Conflict,
            ) => Error::Conflict,
            crate::control::SessionReservationError::Control(
                crate::control::ControlError::Invalid,
            ) => Error::Invalid,
            crate::control::SessionReservationError::UnknownCommit => Error::UnknownCommit,
            _ => Error::Unavailable,
        })?;
    let membership = reservation.membership_id;
    let mapping = reservation.mapping;
    let tx = tokio::time::timeout(Duration::from_secs(10), db.begin())
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)?;
    let outcome=tokio::time::timeout(Duration::from_secs(30),async {
        tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|Error::Unavailable)?;
        let session=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![proof.session_id().into(),proof.principal().into()])).await.map_err(|_|Error::Unavailable)?;
        if session.is_none(){return Err(Error::Denied)}
        let members=tx.query_all_raw(stmt("SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.into(),proof.principal().into()])).await.map_err(|_|Error::Unavailable)?;
        if members.len()!=1{return Err(Error::Denied)}
        let current_id:String=members[0].try_get("","id").map_err(|_|Error::Unavailable)?;
        if current_id!=membership{return Err(Error::Denied)}
        let role:String=members[0].try_get("","role").map_err(|_|Error::Unavailable)?;
        if !role.split(',').map(str::trim).any(|r|r=="owner"||r=="admin"){return Err(Error::Denied)}
        let bound=tx.query_one_raw(stmt("SELECT 1 AS ok FROM pharos_control.tenant_mappings m JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce::text=$3 JOIN pharos_business.manifest b ON b.identity_nonce::text=i.instance_nonce AND b.identity_database=current_database() AND b.owner_role=i.owner_role AND b.app_role=i.app_role WHERE m.organization_id=$1 AND m.tenant_id=$2 AND i.format_version=2 AND b.format_version=10",vec![org.into(),mapping.tenant_id.as_str().into(),expected.3.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        if bound.is_none(){return Err(Error::Unavailable)}
        tx.execute_raw(stmt("INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,$2,$3,'ready') ON CONFLICT DO NOTHING",vec![mapping.tenant_id.as_str().into(),org.into(),expected.3.clone().into()])).await.map_err(|_|Error::Unavailable)?;
        let row=tx.query_one_raw(stmt("SELECT organization_id,identity_nonce,state FROM pharos_business.tenant_lifecycle WHERE tenant_id=$1 FOR UPDATE",vec![mapping.tenant_id.as_str().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;
        let actual_org:String=row.try_get("","organization_id").map_err(|_|Error::Unavailable)?;let nonce:String=row.try_get("","identity_nonce").map_err(|_|Error::Unavailable)?;let state:String=row.try_get("","state").map_err(|_|Error::Unavailable)?;
        if (actual_org.as_str(),nonce.as_str())!=(org,expected.3.as_str()){return Err(Error::Conflict)}
        if state!="ready"{return Err(Error::Conflict)}
        Ok(mapping.tenant_id.clone())
    }).await.unwrap_or(Err(Error::Unavailable));
    match outcome {
        Ok(v) => {
            tokio::time::timeout(Duration::from_secs(15), tx.commit())
                .await
                .map_err(|_| Error::UnknownCommit)?
                .map_err(|_| Error::UnknownCommit)?;
            Ok(v)
        }
        Err(e) => {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), tx.rollback()).await,
                Ok(Ok(()))
            ) {
                return Err(Error::Unavailable);
            }
            Err(e)
        }
    }
}

/// Tenants the principal currently holds with a ready lifecycle row.
/// A reservation alone never appears here; more rows than the cap fail closed.
pub(super) async fn ready_tenants(
    identity: &PgIdentityStore,
    principal: &str,
) -> Result<Vec<(String, String)>> {
    if principal.is_empty() || principal.len() > 512 {
        return Err(Error::Invalid);
    }
    let expected = crate::control::initializer::checked_identity(identity)
        .await
        .map_err(|_| Error::Unavailable)?;
    let db = identity.database();
    super::catalog::validate(&db, &expected.1, &expected.2).await?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT t.organization_id::text AS org, t.tenant_id::text AS tenant \
             FROM pharos_identity.member m \
             JOIN pharos_control.tenant_mappings t ON m.\"organizationId\"=(t.organization_id COLLATE \"default\") \
             JOIN pharos_business.tenant_lifecycle l ON (l.tenant_id,l.organization_id)=(t.tenant_id,t.organization_id) \
             JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce=l.identity_nonce \
             WHERE m.\"userId\"=$1 AND l.state='ready' AND i.format_version=2 \
             ORDER BY t.organization_id COLLATE \"C\", t.tenant_id COLLATE \"C\" LIMIT 257",
            vec![principal.into()],
        ))
        .await
        .map_err(|_| Error::Unavailable)?;
    if rows.len() > 256 {
        return Err(Error::Unavailable);
    }
    rows.into_iter()
        .map(|row| {
            Ok((
                row.try_get("", "org").map_err(|_| Error::Unavailable)?,
                row.try_get("", "tenant").map_err(|_| Error::Unavailable)?,
            ))
        })
        .collect()
}

/// Offline operator provisioning for a migration: the control mapping must
/// already exist and an owner/admin membership must be present. No session is
/// minted; callers must have stopped every writer.
pub(super) async fn provision_offline(
    identity: &PgIdentityStore,
    org: &str,
    tenant: &TenantId,
) -> Result<()> {
    let expected = crate::control::initializer::checked_identity(identity)
        .await
        .map_err(|_| Error::Unavailable)?;
    let db = identity.database();
    super::catalog::validate(&db, &expected.1, &expected.2).await?;
    let tx = tokio::time::timeout(Duration::from_secs(10), db.begin())
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)?;
    let outcome = tokio::time::timeout(Duration::from_secs(30), async {
        tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'")
            .await
            .map_err(|_| Error::Unavailable)?;
        let mapped = tx
            .query_one_raw(stmt(
                "SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",
                vec![tenant.as_str().into()],
            ))
            .await
            .map_err(|_| Error::Unavailable)?;
        let org_now: String = mapped
            .ok_or(Error::Denied)?
            .try_get("", "organization_id")
            .map_err(|_| Error::Unavailable)?;
        if org_now != org {
            return Err(Error::Conflict);
        }
        let owners = tx
            .query_one_raw(stmt(
                "SELECT 1 AS ok FROM pharos_identity.member WHERE \"organizationId\"=$1 AND role IN ('owner','admin') LIMIT 1",
                vec![org.into()],
            ))
            .await
            .map_err(|_| Error::Unavailable)?;
        if owners.is_none() {
            return Err(Error::Denied);
        }
        tx.execute_raw(stmt(
            "INSERT INTO pharos_business.tenant_lifecycle(tenant_id,organization_id,identity_nonce,state) VALUES($1,$2,$3,'ready') ON CONFLICT DO NOTHING",
            vec![tenant.as_str().into(), org.into(), expected.3.clone().into()],
        ))
        .await
        .map_err(|_| Error::Unavailable)?;
        let row = tx
            .query_one_raw(stmt(
                "SELECT organization_id,identity_nonce,state FROM pharos_business.tenant_lifecycle WHERE tenant_id=$1 FOR UPDATE",
                vec![tenant.as_str().into()],
            ))
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::Unavailable)?;
        let actual_org: String = row.try_get("", "organization_id").map_err(|_| Error::Unavailable)?;
        let nonce: String = row.try_get("", "identity_nonce").map_err(|_| Error::Unavailable)?;
        let state: String = row.try_get("", "state").map_err(|_| Error::Unavailable)?;
        if (actual_org.as_str(), nonce.as_str()) != (org, expected.3.as_str()) || state != "ready" {
            return Err(Error::Conflict);
        }
        Ok(())
    })
    .await
    .unwrap_or(Err(Error::Unavailable));
    match outcome {
        Ok(()) => {
            tokio::time::timeout(Duration::from_secs(15), tx.commit())
                .await
                .map_err(|_| Error::UnknownCommit)?
                .map_err(|_| Error::UnknownCommit)?;
            Ok(())
        }
        Err(e) => {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), tx.rollback()).await,
                Ok(Ok(()))
            ) {
                return Err(Error::Unavailable);
            }
            Err(e)
        }
    }
}
