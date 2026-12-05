//! Checked read-only peer authorization. The sealed Node ledger measurement
//! covers the existing ledger, not this module; peer CI validates this reader.
use super::{NodeCredentialError, NodeDiscovery, NodeFenceError, PgNodeStore};
use crate::{
    TenantId,
    identity::PgIdentityStore,
    nodes::{NodeBinding, NodeError, same_owner_peers},
};
use better_auth::seaorm::sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use std::time::Duration;

pub struct PgNodePeerReader {
    db: DatabaseConnection,
}
impl PgNodePeerReader {
    pub async fn open(identity: &PgIdentityStore) -> Result<Self, NodeError> {
        // Preserve the established catalog/ACL/identity validation boundary.
        PgNodeStore::open(identity).await?;
        Ok(Self {
            db: identity.database(),
        })
    }
    pub async fn read(
        &self,
        token: &str,
        tenant: &TenantId,
    ) -> Result<(NodeBinding, Vec<NodeBinding>), NodeCredentialError> {
        use NodeCredentialError as E;
        fn map(e: NodeFenceError) -> E {
            match e {
                NodeFenceError::InvalidCredential => E::InvalidCredential,
                NodeFenceError::Denied => E::Denied,
                NodeFenceError::Unavailable => E::Unavailable,
            }
        }
        let discovered = tokio::time::timeout(
            Duration::from_secs(10),
            NodeDiscovery::discover(&self.db, tenant.as_str(), token),
        )
        .await
        .map_err(|_| E::Unavailable)?
        .map_err(map)?;
        let tx = tokio::time::timeout(Duration::from_secs(10), self.db.begin())
            .await
            .map_err(|_| E::Unavailable)?
            .map_err(|_| E::Unavailable)?;
        let result=tokio::time::timeout(Duration::from_secs(30), async {
            tx.execute_raw(Statement::from_string(DbBackend::Postgres,"SET LOCAL lock_timeout = '5s'".to_owned())).await.map_err(|_| E::Unavailable)?;
            let witness=discovered.lock(&tx).await.map_err(map)?;
            let rows=tx.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT tenant,principal,node_id,local_id,membership_id FROM pharos_nodes.credentials WHERE tenant=$1 AND NOT revoked FOR SHARE",vec![tenant.as_str().into()])).await.map_err(|_| E::Unavailable)?;
            let mut bindings=Vec::with_capacity(rows.len());
            for row in rows { bindings.push(NodeBinding { tenant:row.try_get("","tenant").map_err(|_|E::Unavailable)?, principal:row.try_get("","principal").map_err(|_|E::Unavailable)?, node_id:row.try_get("","node_id").map_err(|_|E::Unavailable)?, local_node_id:row.try_get("","local_id").map_err(|_|E::Unavailable)?, membership_id:row.try_get("","membership_id").map_err(|_|E::Unavailable)? }); }
            let matching:Vec<_>=bindings.iter().filter(|b|b.tenant==witness.tenant() && b.node_id==witness.node() && b.principal==witness.principal() && b.membership_id==witness.membership()).collect();
            let [requester]=matching.as_slice() else { return Err(E::Denied) };
            let peers=same_owner_peers(requester,&bindings).map_err(|e|match e {NodeError::Unavailable=>E::Unavailable,_=>E::Denied})?;
            Ok(((*requester).clone(),peers))
        }).await.unwrap_or(Err(E::Unavailable));
        match result {
            Ok(value) => {
                tokio::time::timeout(Duration::from_secs(15), tx.commit())
                    .await
                    .map_err(|_| E::Unavailable)?
                    .map_err(|_| E::Unavailable)?;
                Ok(value)
            }
            Err(error) => {
                tokio::time::timeout(Duration::from_secs(15), tx.rollback())
                    .await
                    .map_err(|_| E::Unavailable)?
                    .map_err(|_| E::Unavailable)?;
                Err(error)
            }
        }
    }
}
