//! Private PostgreSQL invitation operations. No plaintext token is persisted.
use crate::identity::{
    PgIdentityStore,
    invitations::{Invitation, InvitationError as E},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, E>;
async fn bounded<T>(f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(30), f)
        .await
        .map_err(|_| E::Unavailable)?
}
async fn commit(tx: better_auth::seaorm::sea_orm::DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(15), tx.commit())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
async fn rollback(tx: better_auth::seaorm::sea_orm::DatabaseTransaction) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), tx.rollback())
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(|_| E::Unavailable)
}
fn stmt(sql: &str, values: Vec<better_auth::seaorm::sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
fn valid_token(token: &str) -> bool {
    token.len() == 69 && token.starts_with("phi1_") && hex::decode(&token[5..]).is_ok()
}
fn input(tenant: &str, org: &str, email: &str, role: &str, framework_id: &str) -> bool {
    [tenant, org, framework_id]
        .iter()
        .all(|s| !s.is_empty() && s.len() <= 512)
        && matches!(role, "member" | "admin")
        && (3..=254).contains(&email.len())
        && email.is_ascii()
        && email == email.to_ascii_lowercase()
        && email.contains('@')
        && !email
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}
fn row(r: &better_auth::seaorm::sea_orm::QueryResult) -> Result<Invitation> {
    Ok(Invitation {
        id: r.try_get("", "id").map_err(|_| E::Unavailable)?,
        tenant: r.try_get("", "tenant").map_err(|_| E::Unavailable)?,
        organization: r.try_get("", "organization").map_err(|_| E::Unavailable)?,
        email: r.try_get("", "email").map_err(|_| E::Unavailable)?,
        role: r.try_get("", "role").map_err(|_| E::Unavailable)?,
        framework_id: r.try_get("", "framework_id").map_err(|_| E::Unavailable)?,
        expires: r.try_get("", "expires").map_err(|_| E::Unavailable)?,
        status: r.try_get("", "status").map_err(|_| E::Unavailable)?,
    })
}
fn identity_database(identity: &PgIdentityStore) -> DatabaseConnection {
    identity.database()
}
#[derive(Clone)]
pub(crate) struct PgInvitationStore {
    db: DatabaseConnection,
}
impl PgInvitationStore {
    pub(crate) async fn initialize(checked: &PgIdentityStore, migration_url: &str) -> Result<Self> {
        crate::control::initializer::initialize(
            crate::control::initializer::ComponentKind::Invitation,
            checked,
            crate::control::initializer::MigrationCredential(migration_url),
        )
        .await
        .map_err(|_| E::Unavailable)?;
        Self::open(checked).await
    }
    pub(crate) async fn open(checked: &PgIdentityStore) -> Result<Self> {
        bounded(Self::open_inner(checked)).await
    }
    async fn open_inner(checked: &PgIdentityStore) -> Result<Self> {
        let id = crate::control::initializer::checked_identity(checked)
            .await
            .map_err(|_| E::Unavailable)?;
        let db = identity_database(checked);
        let rows = db.query_all_raw(stmt("SELECT format_version, identity_nonce::text AS nonce, identity_database, owner_role, app_role FROM pharos_invitations.manifest",vec![])).await.map_err(|_| E::Unavailable)?;
        if rows.len() != 1 {
            return Err(E::Unavailable);
        }
        let r = &rows[0];
        let version: i32 = r
            .try_get("", "format_version")
            .map_err(|_| E::Unavailable)?;
        let nonce: String = r.try_get("", "nonce").map_err(|_| E::Unavailable)?;
        let database: String = r
            .try_get("", "identity_database")
            .map_err(|_| E::Unavailable)?;
        let owner: String = r.try_get("", "owner_role").map_err(|_| E::Unavailable)?;
        let app: String = r.try_get("", "app_role").map_err(|_| E::Unavailable)?;
        if version != 2 || (&database, &owner, &app, &nonce) != (&id.0, &id.1, &id.2, &id.3) {
            return Err(E::Unavailable);
        }
        super::journal_catalog::validate(checked)
            .await
            .map_err(|_| E::Unavailable)?;
        Ok(Self { db })
    }
    pub(crate) async fn create(
        &self,
        tenant: &str,
        org: &str,
        email: &str,
        role: &str,
        framework_id: &str,
    ) -> Result<(Invitation, String)> {
        if !input(tenant, org, email, role, framework_id) {
            return Err(E::Invalid);
        }
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let outcome:Result<(Invitation,String)> = bounded(async {
            tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|E::Unavailable)?;
            tx.execute_raw(stmt("INSERT INTO pharos_invitations.tenant_quota_guard(tenant) VALUES($1) ON CONFLICT DO NOTHING",vec![tenant.into()])).await.map_err(|_|E::Unavailable)?;
            tx.query_one_raw(stmt("SELECT tenant FROM pharos_invitations.tenant_quota_guard WHERE tenant=$1 FOR UPDATE",vec![tenant.into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?;
            // Sample DB wall clock once after the quota lock; waiting must not extend the TTL.
            let time:i64=tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get("","value").map_err(|_|E::Unavailable)?;
            let count:i64=tx.query_one_raw(stmt("SELECT count(*)::bigint AS value FROM pharos_invitations.invitations WHERE tenant=$1 AND status IN ('pending','processing') AND expires >= $2",vec![tenant.into(),time.into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get("","value").map_err(|_|E::Unavailable)?;
            if count>=100 {return Err(E::Conflict)}
            let mut random=[0u8;32]; OsRng.fill_bytes(&mut random); let token=format!("phi1_{}",hex::encode(random));
            let invitation=Invitation{id:uuid::Uuid::new_v4().to_string(),tenant:tenant.into(),organization:org.into(),email:email.into(),role:role.into(),framework_id:framework_id.into(),expires:time.checked_add(86400).ok_or(E::Unavailable)?,status:"pending".into()};
            tx.execute_raw(stmt("INSERT INTO pharos_invitations.invitations(id,token_digest,tenant,organization,email,role,framework_id,expires,status) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'pending')",vec![invitation.id.clone().into(),digest(&token).into(),tenant.into(),org.into(),email.into(),role.into(),framework_id.into(),invitation.expires.into()])).await.map_err(|_|E::Unavailable)?;
            Ok((invitation,token))
        }).await;
        match outcome {
            Ok(value) => {
                commit(tx).await?;
                Ok(value)
            }
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    pub(crate) async fn list(&self, tenant: &str) -> Result<Vec<Invitation>> {
        bounded(async {
        self.db.query_all_raw(stmt("SELECT id,tenant,organization,email,role,framework_id,expires,status FROM pharos_invitations.invitations WHERE tenant=$1 ORDER BY expires DESC,id",vec![tenant.into()])).await.map_err(|_|E::Unavailable)?.iter().map(row).collect()
        }).await
    }
    pub(crate) async fn lookup(&self, token: &str) -> Result<Invitation> {
        bounded(async {
        if !valid_token(token) {
            return Err(E::Denied);
        }
        let r=self.db.query_one_raw(stmt("SELECT id,tenant,organization,email,role,framework_id,expires,status FROM pharos_invitations.invitations WHERE token_digest=$1",vec![digest(token).into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Denied)?;
        row(&r)
        }).await
    }
    pub(crate) async fn claim(&self, token: &str) -> Result<Invitation> {
        let tx = bounded(async { self.db.begin().await.map_err(|_| E::Unavailable) }).await?;
        let result:Result<Invitation>=bounded(async {
            tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|E::Unavailable)?;
            let r=tx.query_one_raw(stmt("SELECT id,tenant,organization,email,role,framework_id,expires,status FROM pharos_invitations.invitations WHERE token_digest=$1 FOR UPDATE",vec![digest(token).into()])).await.map_err(|_|E::Unavailable)?.ok_or(E::Denied)?;
            let mut item=row(&r)?;
            let now:i64=tx.query_one_raw(stmt("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS value",vec![])).await.map_err(|_|E::Unavailable)?.ok_or(E::Unavailable)?.try_get("","value").map_err(|_|E::Unavailable)?;
            if item.status!="pending" || item.expires<now {return Err(E::Conflict)}
            tx.execute_raw(stmt("UPDATE pharos_invitations.invitations SET status='processing' WHERE id=$1",vec![item.id.clone().into()])).await.map_err(|_|E::Unavailable)?;
            item.status="processing".into();Ok(item)
        }).await;
        match result {
            Ok(item) => {
                commit(tx).await?;
                Ok(item)
            }
            Err(e) => {
                rollback(tx).await?;
                Err(e)
            }
        }
    }
    pub(crate) async fn finish(&self, id: &str) -> Result<()> {
        bounded(async {
        let r=self.db.execute_raw(stmt("UPDATE pharos_invitations.invitations SET status='accepted' WHERE id=$1 AND status='processing'",vec![id.into()])).await.map_err(|_|E::Unavailable)?;
        if r.rows_affected() != 1 {
            return Err(E::Conflict);
        }
        Ok(())
        }).await
    }
    pub(crate) async fn revoke(&self, tenant: &str, id: &str) -> Result<()> {
        bounded(async {
        let r=self.db.execute_raw(stmt("UPDATE pharos_invitations.invitations SET status='revoked' WHERE tenant=$1 AND id=$2 AND status='pending'",vec![tenant.into(),id.into()])).await.map_err(|_|E::Unavailable)?;
        if r.rows_affected() != 1 {
            return Err(E::Denied);
        }
        Ok(())
        }).await
    }
}
