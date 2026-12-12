//! Private child of business::store. Requires independently checked Business v8.
//! Both identity member rows are held before the existing tenant/channel gates.
use super::*;
fn transition(role:&str,active:bool,enabled:bool)->Result<bool>{
 if role=="owner"{return Err(Error::Conflict)}
 if !matches!(role,"member"|"reviewer"){return Err(Error::Unavailable)}
 Ok(active!=enabled)
}

impl CheckedTenant {
 pub(in crate::business) async fn resolve_human_membership(&self,principal:&str)->Result<String> {
  if !valid(principal){return Err(Error::Invalid)}
  let row=self.db.query_one_raw(stmt("SELECT id FROM pharos_identity.member WHERE \"organizationId\"=$1 AND \"userId\"=$2 LIMIT 1",vec![self.org.clone().into(),principal.into()])).await.map_err(|_|Error::Unavailable)?;
  row.ok_or(Error::Denied)?.try_get("","id").map_err(|_|Error::Unavailable)
 }
 pub(in crate::business) async fn change_human_channel_member(&self,a:&Actor,ch:&str,target_id:&str,role:&str,enabled:bool,key:&str)->Result<()> {
  if !valid(ch)||!valid(target_id)||!valid(key)||!matches!(role,"member"|"reviewer"){return Err(Error::Invalid)}
  with_tx!(self,tx,{
   tx.execute_unprepared("SET LOCAL idle_in_transaction_session_timeout = '15s'").await.map_err(|_|Error::Unavailable)?;
   let sid=self.session.as_ref().ok_or(Error::Denied)?;
   let session=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp() FOR SHARE",vec![sid.clone().into(),a.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;
   if session.is_none(){return Err(Error::Denied)}
   let rows=tx.query_all_raw(stmt("SELECT id,\"userId\" AS principal,role FROM pharos_identity.member WHERE \"organizationId\"=$1 AND (id=$2 OR id=$3) ORDER BY id COLLATE \"C\" FOR SHARE",vec![self.org.clone().into(),a.membership.clone().into(),target_id.into()])).await.map_err(|_|Error::Unavailable)?;
   let mut caller=None;let mut target=None;
   for row in rows {let id:String=row.try_get("","id").map_err(|_|Error::Unavailable)?;let principal:String=row.try_get("","principal").map_err(|_|Error::Unavailable)?;let role:String=row.try_get("","role").map_err(|_|Error::Unavailable)?;
    if !role.split(',').map(str::trim).all(|r|matches!(r,"owner"|"admin"|"member")){return Err(Error::Denied)}
    if id==a.membership {if caller.replace(principal.clone()).is_some(){return Err(Error::Unavailable)}}
    if id==target_id {if target.replace(principal).is_some(){return Err(Error::Unavailable)}}
   }
   if caller.as_deref()!=Some(a.principal.as_str()){return Err(Error::Denied)}let target=target.ok_or(Error::Denied)?;
   // Reuses all current session, identity uniqueness, mapping, catalog and tenant
   // checks after both involved identity rows are locked in deterministic order.
   self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
   let owner=tx.query_one_raw(stmt("SELECT role FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 AND active FOR SHARE",vec![self.tenant.clone().into(),ch.into(),a.principal.clone().into(),a.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Denied)?;
   if owner.try_get::<String>("","role").map_err(|_|Error::Unavailable)?!="owner"{return Err(Error::Denied)}
   let live=tx.query_one_raw(stmt("SELECT id FROM pharos_identity.session WHERE id=$1 AND \"userId\"=$2 AND \"expiresAt\">clock_timestamp()",vec![sid.clone().into(),a.principal.clone().into()])).await.map_err(|_|Error::Unavailable)?;if live.is_none(){return Err(Error::Denied)}
   let scope=format!("{}:{ch}",ch.len());let fp=fingerprint(&["human-member",target_id,role,if enabled{"add"}else{"remove"}]);
   if self.replay(tx,a,"human-member",&scope,key,&fp).await?.is_some(){return Ok(())}
   let existing=tx.query_one_raw(stmt("SELECT role,active FROM pharos_business.channel_members WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4 FOR UPDATE",vec![self.tenant.clone().into(),ch.into(),target.clone().into(),target_id.into()])).await.map_err(|_|Error::Unavailable)?;
   let changed=if let Some(row)=existing {
    let old_role:String=row.try_get("","role").map_err(|_|Error::Unavailable)?;let active:bool=row.try_get("","active").map_err(|_|Error::Unavailable)?;
    if !transition(&old_role,active,enabled)? && (!enabled || old_role==role) {false} else {
     tx.execute_raw(stmt("UPDATE pharos_business.channel_members SET role=$5,active=$6 WHERE tenant_id=$1 AND channel_id=$2 AND principal_id=$3 AND membership_id=$4",vec![self.tenant.clone().into(),ch.into(),target.clone().into(),target_id.into(),(if enabled {role} else {old_role.as_str()}).into(),enabled.into()])).await.map_err(|_|Error::Unavailable)?;true
    }
   }else if enabled {
    tx.execute_raw(stmt("INSERT INTO pharos_business.channel_members(tenant_id,channel_id,principal_id,membership_id,role,active) VALUES($1,$2,$3,$4,$5,true)",vec![self.tenant.clone().into(),ch.into(),target.clone().into(),target_id.into(),role.into()])).await.map_err(|_|Error::Unavailable)?;true
   }else {false};
   self.record(tx,a,"human-member",&scope,key,&fp,target_id).await?;
   if changed {self.event(tx,a,ch,"channel_member_changed",target_id).await?}Ok(())
  })
 }
}

#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn transition_is_idempotent_and_never_changes_owner() {
  assert!(matches!(transition("owner",true,false),Err(Error::Conflict)));
  assert!(matches!(transition("owner",true,true),Err(Error::Conflict)));
  assert_eq!(transition("reviewer",true,false).ok(),Some(true));
  assert_eq!(transition("member",true,true).ok(),Some(false));
  assert_eq!(transition("member",false,false).ok(),Some(false));
  assert_eq!(transition("member",true,false).ok(),Some(true));
  assert_eq!(transition("member",false,true).ok(),Some(true));
 }
}
