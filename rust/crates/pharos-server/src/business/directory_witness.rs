//! Fixed HITL authority check; only the Node-owned same-transaction witness is accepted.
use super::store::Error;
use better_auth::seaorm::sea_orm::{ConnectionTrait,DbBackend,Statement,Value};
fn stmt(sql:&str, values:Vec<Value>)->Statement {Statement::from_sql_and_values(DbBackend::Postgres,sql,values)}
fn opaque(s:&str)->bool {!s.is_empty()&&s.len()<=128&&s.bytes().all(|c|c.is_ascii_alphanumeric()||b"-_.~".contains(&c))}
use crate::nodes::LockedNodeWitness;
/// Node authority must first validate this namespace's closed catalog gate.
/// The witness can only be issued after same-pool member/tenant/guard/credential
/// locks; it is not a caller-supplied Binding or a free DatabaseTransaction.
pub(crate) async fn check_session_channel(w:&LockedNodeWitness<'_>,session:&str,channel:&str)->std::result::Result<(),Error> {
 if !opaque(session)||!opaque(channel){return Err(Error::Invalid)}
 let tx=w.transaction();
 super::store::directory_catalog::validate_witness(tx).await?;
 let current=tx.query_one_raw(stmt("SELECT c.channel_id FROM pharos_business.channels c JOIN pharos_business.channel_members m USING(tenant_id,channel_id) WHERE c.tenant_id=$1 AND c.channel_id=$2 AND NOT c.deleted AND m.principal_id=$3 AND m.membership_id=$4 AND m.active FOR SHARE OF c,m",vec![w.tenant().into(),channel.into(),w.principal().into(),w.membership().into()])).await.map_err(|_|Error::Unavailable)?;
 if current.is_none(){return Err(Error::Denied)}
 let row=tx.query_one_raw(stmt("SELECT session_ref FROM pharos_directory.sessions WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 AND owner_principal=$4 AND owner_member=$5 FOR SHARE",vec![w.tenant().into(),w.node().into(),session.into(),w.principal().into(),w.membership().into()])).await.map_err(|_|Error::Unavailable)?;
 if row.is_none(){return Err(Error::Denied)}
 let bound=tx.query_one_raw(stmt("SELECT channel_id FROM pharos_directory.session_channels WHERE tenant=$1 AND node_id=$2 AND session_ref=$3 AND channel_id=$4 FOR SHARE",vec![w.tenant().into(),w.node().into(),session.into(),channel.into()])).await.map_err(|_|Error::Unavailable)?;
 if bound.is_none(){return Err(Error::Denied)}Ok(())
}
#[cfg(test)]
mod tests {
 use super::*;
 // Type-checks the exact Node caller signature and preserves Denied vs Unavailable.
 async fn exact_node_call(w:&LockedNodeWitness<'_>,session:&str,channel:&str)->std::result::Result<(),Error>{
  super::check_session_channel(w,session,channel).await.map_err(|e|match e{Error::Denied=>Error::Denied,Error::Invalid=>Error::Invalid,_=>Error::Unavailable})
 }
 #[test] fn identifier_boundary_is_closed(){assert!(opaque("session_A.1"));assert!(!opaque(""));assert!(!opaque("session/private"));}
}
