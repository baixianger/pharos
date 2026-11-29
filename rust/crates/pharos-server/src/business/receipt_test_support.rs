//! Feature-gated fixture setup using the real Node credential and Worker checks.
//! No database connection, SQL, or fabricated authority is exposed to callers.
use super::WorkerScope;
use crate::{identity::PgIdentityStore,nodes::PgNodeStore,TenantId};
use crate::business::HumanBusinessError;

/// Publish a fixture grant through the same checked Node credential kernel.
/// It remains subject to the normal catalog and identity gates.
pub async fn publish_fixture_grant(identity:&PgIdentityStore,tenant:&TenantId,node_token:&str,channel:&str,grant:&str,session:&str,expires:i64)->Result<(),HumanBusinessError>{
 let nodes=PgNodeStore::open(identity).await.map_err(|_|HumanBusinessError::Unavailable)?;
 let proof=nodes.credential_proof(node_token).await.map_err(|_|HumanBusinessError::Denied)?;
 let worker=WorkerScope::open(identity,tenant,proof).await?;
 Ok(worker.publish_grant(channel,grant,session,None,expires,1,true).await?)
}
