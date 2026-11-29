//! Crate-private view of an exact Node credential locked in a checked pool
//! transaction. Construction remains private to the authority module.
use better_auth::seaorm::sea_orm::DatabaseTransaction;

pub(crate) struct LockedNodeWitness<'tx> {
    tx: &'tx DatabaseTransaction,
    tenant: String,
    node: String,
    principal: String,
    membership: String,
}

impl<'tx> LockedNodeWitness<'tx> {
    pub(crate) fn transaction(&self) -> &'tx DatabaseTransaction {
        self.tx
    }
    pub(crate) fn tenant(&self) -> &str {
        &self.tenant
    }
    pub(crate) fn node(&self) -> &str {
        &self.node
    }
    pub(crate) fn principal(&self) -> &str {
        &self.principal
    }
    pub(crate) fn membership(&self) -> &str {
        &self.membership
    }
}

use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, Value,
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeFenceError {
    InvalidCredential,
    Denied,
    Unavailable,
}
fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
async fn rows<C: ConnectionTrait>(
    db: &C,
    sql: &str,
    values: Vec<Value>,
) -> Result<Vec<QueryResult>, NodeFenceError> {
    db.query_all_raw(statement(sql, values))
        .await
        .map_err(|_| NodeFenceError::Unavailable)
}
fn text(row: &QueryResult, key: &str) -> Result<String, NodeFenceError> {
    row.try_get("", key)
        .map_err(|_| NodeFenceError::Unavailable)
}

// Discovery is deliberately untrusted; every field is rechecked under locks.
pub(crate) struct NodeDiscovery {
    digest: Vec<u8>,
    tenant: String,
    node: String,
    principal: String,
    membership: String,
    local_id: String,
}
impl NodeDiscovery {
    pub(crate) async fn discover(
        db: &DatabaseConnection,
        tenant: &str,
        bearer: &str,
    ) -> Result<Self, NodeFenceError> {
        if bearer.len() != 69 || !bearer.starts_with("phn1_") || hex::decode(&bearer[5..]).is_err()
        {
            return Err(NodeFenceError::InvalidCredential);
        }
        let digest = Sha256::digest(bearer.as_bytes()).to_vec();
        let found=rows(db,"SELECT tenant,node_id,principal,membership_id,local_id FROM pharos_nodes.credentials WHERE digest=$1 AND NOT revoked",vec![digest.clone().into()]).await?;
        let row = match found.as_slice() {
            [] => return Err(NodeFenceError::InvalidCredential),
            [row] => row,
            _ => return Err(NodeFenceError::Unavailable),
        };
        let actual_tenant = text(row, "tenant")?;
        if actual_tenant != tenant {
            return Err(NodeFenceError::Denied);
        }
        Ok(Self {
            digest,
            tenant: actual_tenant,
            node: text(row, "node_id")?,
            principal: text(row, "principal")?,
            membership: text(row, "membership_id")?,
            local_id: text(row, "local_id")?,
        })
    }
    pub(crate) async fn lock<'tx>(
        self,
        tx: &'tx DatabaseTransaction,
    ) -> Result<LockedNodeWitness<'tx>, NodeFenceError> {
        // Unique current membership must be enforced by a live v2 constraint,
        // so a concurrent insertion cannot create an unlocked phantom.
        let v2=rows(tx,"SELECT 1 AS ok FROM pharos_identity.pharos_identity_manifest m JOIN pg_catalog.pg_namespace n ON n.nspname='pharos_identity' JOIN pg_catalog.pg_class r ON r.relnamespace=n.oid AND r.relname='member' JOIN pg_catalog.pg_constraint c ON c.conrelid=r.oid AND c.conname='member_organization_user_unique' JOIN pg_catalog.pg_index i ON i.indexrelid=c.conindid WHERE m.format_version=2 AND (SELECT count(*) FROM pharos_identity.pharos_identity_manifest)=1 AND c.contype='u' AND c.convalidated AND c.conenforced AND NOT c.condeferrable AND i.indisvalid AND i.indisready AND i.indislive AND i.indisunique AND i.indimmediate AND NOT i.indnullsnotdistinct AND c.conkey=ARRAY[(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='organizationId'),(SELECT attnum FROM pg_catalog.pg_attribute WHERE attrelid=r.oid AND attname='userId')]::smallint[]",vec![]).await?;
        if v2.len() != 1 {
            return Err(NodeFenceError::Unavailable);
        }
        let mapping = rows(
            tx,
            "SELECT organization_id FROM pharos_control.tenant_mappings WHERE tenant_id=$1",
            vec![self.tenant.clone().into()],
        )
        .await?;
        let [mapping] = mapping.as_slice() else {
            return Err(NodeFenceError::Denied);
        };
        let org = text(mapping, "organization_id")?;
        let member=rows(tx,"SELECT id,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 ORDER BY id LIMIT 2 FOR SHARE",vec![org.clone().into(),self.principal.clone().into()]).await?;
        let [member] = member.as_slice() else {
            return Err(NodeFenceError::Denied);
        };
        let role = text(member, "role")?;
        if text(member, "id")? != self.membership
            || role.is_empty()
            || role
                .split(',')
                .map(str::trim)
                .any(|r| !matches!(r, "owner" | "admin" | "member"))
        {
            return Err(NodeFenceError::Denied);
        }
        let life=rows(tx,"SELECT t.tenant_id FROM pharos_business.tenant_lifecycle t JOIN pharos_control.tenant_mappings m ON (m.tenant_id,m.organization_id)=(t.tenant_id,t.organization_id) JOIN pharos_identity.pharos_identity_manifest i ON i.instance_nonce=t.identity_nonce WHERE t.tenant_id=$1 AND t.organization_id=$2 AND t.state='ready' AND i.format_version=2 FOR UPDATE OF t",vec![self.tenant.clone().into(),org.into()]).await?;
        if life.len() != 1 {
            return Err(NodeFenceError::Denied);
        }
        let guard = rows(
            tx,
            "SELECT principal FROM pharos_nodes.guards WHERE tenant=$1 AND principal=$2 FOR UPDATE",
            vec![self.tenant.clone().into(), self.principal.clone().into()],
        )
        .await?;
        if guard.len() != 1 {
            return Err(NodeFenceError::Denied);
        }
        let exact=rows(tx,"SELECT local_id FROM pharos_nodes.credentials WHERE digest=$1 AND tenant=$2 AND principal=$3 AND node_id=$4 AND membership_id=$5 AND NOT revoked FOR SHARE",vec![self.digest.into(),self.tenant.clone().into(),self.principal.clone().into(),self.node.clone().into(),self.membership.clone().into()]).await?;
        let [exact] = exact.as_slice() else {
            return Err(NodeFenceError::Denied);
        };
        if text(exact, "local_id")? != self.local_id {
            return Err(NodeFenceError::Denied);
        }
        Ok(LockedNodeWitness {
            tx,
            tenant: self.tenant,
            node: self.node,
            principal: self.principal,
            membership: self.membership,
        })
    }
}
