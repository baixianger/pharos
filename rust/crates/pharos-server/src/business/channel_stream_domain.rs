//! WIP: include as a private child of `business::store` after `with_tx!`.
//! Human-session operations only; guest and Agent admission require distinct proofs.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::business) struct AgentActor {pub agent:String,pub owner:String,pub membership:String,pub session_ref:Option<String>}
#[derive(Clone,Debug)]
pub(in crate::business) struct ChannelMessage {
    pub id: String, pub channel: String, pub body: String,
    pub kind: String, pub actor: String, pub owner: String,
    pub session: Option<String>, pub reply: Option<String>, pub created_at_ms:i64,
}
fn decode(row: &better_auth::seaorm::sea_orm::QueryResult) -> Result<ChannelMessage> {
    let kind: String = row.try_get("", "author_kind").map_err(|_|Error::Unavailable)?;
    if !matches!(kind.as_str(), "human"|"agent") { return Err(Error::Unavailable) }
    Ok(ChannelMessage {
        id: row.try_get("", "message_id").map_err(|_|Error::Unavailable)?,
        channel: row.try_get("", "channel_id").map_err(|_|Error::Unavailable)?,
        body: row.try_get("", "body").map_err(|_|Error::Unavailable)?, kind,
        actor: row.try_get("", "author_actor_id").map_err(|_|Error::Unavailable)?,
        owner: row.try_get("", "author_principal").map_err(|_|Error::Unavailable)?,
        session: row.try_get("", "author_session_ref").map_err(|_|Error::Unavailable)?,
        reply: row.try_get("", "reply_id").map_err(|_|Error::Unavailable)?,
        created_at_ms: row.try_get("", "created_at_ms").map_err(|_|Error::Unavailable)?,
    })
}
impl CheckedTenant {
    /// `None` means cursor not found within the authorized exact channel.
    pub(in crate::business) async fn channel_page_checked(&self, a:&Actor, ch:&str, before:Option<&str>, after:Option<&str>, limit:u32) -> Result<Option<Vec<ChannelMessage>>> {
        if !valid(ch) || !(1..=100).contains(&limit) || (before.is_some() && after.is_some()) || before.or(after).is_some_and(|x|!valid(x)) { return Err(Error::Invalid) }
        with_tx!(self,tx,{
            self.authorize(tx,a).await?; self.channel(tx,a,ch).await?;
            let cursor=if let Some(id)=before.or(after) {
                let row=tx.query_one_raw(stmt("SELECT commit_cursor FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![self.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?;
                match row {Some(r)=>Some(r.try_get::<i64>("","commit_cursor").map_err(|_|Error::Unavailable)?),None=>return Ok(None)}
            } else {None};
            let reverse=after.is_none();
            let sql=if reverse {"SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id IS NULL AND ($3::bigint IS NULL OR commit_cursor<$3) ORDER BY commit_cursor DESC LIMIT $4"} else {"SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND thread_id IS NULL AND commit_cursor>$3 ORDER BY commit_cursor ASC LIMIT $4"};
            let rows=tx.query_all_raw(stmt(sql,vec![self.tenant.clone().into(),ch.into(),cursor.into(),(limit as i64).into()])).await.map_err(|_|Error::Unavailable)?;
            let mut values=rows.iter().map(decode).collect::<Result<Vec<_>>>()?;if reverse {values.reverse()} Ok(Some(values))
        })
    }
    /// Human-only effect. Authorization, replay, message, receipt and outbox share one transaction.
    pub(in crate::business) async fn channel_send_checked(&self,a:&Actor,ch:&str,body:&str,key:&str,reply:Option<&str>,origin:Option<&crate::business::ClientOrigin>)->Result<ChannelMessage>{
        if !valid(ch)||!valid(key)||body.trim().is_empty()||body.len()>16384||reply.is_some_and(|x|!valid(x)){return Err(Error::Invalid)}
        // The canonical SQLite delivery path trims before fingerprint and storage.
        let body=body.trim();
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            let scope=format!("{}:{ch}",ch.len());let fp=if let Some(r)=reply {fingerprint(&["send","",body,r])}else{fingerprint(&["send","",body])};
            let id=if let Some(id)=self.replay(tx,a,"send",&scope,key,&fp).await? {id} else {
                if let Some(r)=reply {if tx.query_one_raw(stmt("SELECT message_id FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![self.tenant.clone().into(),ch.into(),r.into()])).await.map_err(|_|Error::Unavailable)?.is_none(){return Err(Error::Denied)}}
                let cursor=self.reserve_event(tx,ch).await?;let id=uuid::Uuid::new_v4().to_string();
                tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,commit_cursor,reply_id) VALUES($1,$2,$3,NULL,$4,$5,$6,'human',$5,NULL,$7,$8)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),body.into(),a.principal.clone().into(),a.membership.clone().into(),cursor.into(),reply.map(str::to_owned).into()])).await.map_err(|_|Error::Unavailable)?;
                if let Some(o)=origin { tx.execute_raw(stmt("INSERT INTO pharos_superagent.message_origins(tenant,channel,message_id,client_kind,client_instance,node_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),o.kind.clone().into(),o.instance.clone().into(),o.node.clone().into()])).await.map_err(|_|Error::Unavailable)?; }
                self.record(tx,a,"send",&scope,key,&fp,&id).await?;self.event_at(tx,a,ch,cursor,"channel_message_posted",&id).await?;id
            };
            let row=tx.query_one_raw(stmt("SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![self.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;decode(&row)
        })
    }
    /// Agent posting: the credential, capability and channel membership are all
    /// rechecked inside this transaction; author fields come from the proof only.
    pub(in crate::business) async fn channel_send_agent_checked(&self,ag:&AgentActor,digest:&[u8],ch:&str,body:&str,key:&str)->Result<ChannelMessage>{
        if !valid(ch)||!valid(key)||body.trim().is_empty()||body.len()>16384||digest.len()!=32{return Err(Error::Invalid)}
        let body=body.trim();
        with_tx!(self,tx,{
            let ready=tx.query_one_raw(stmt("SELECT 1 FROM pharos_business.tenant_lifecycle WHERE tenant_id=$1 AND state='ready'",vec![self.tenant.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if ready.is_none(){return Err(Error::Denied)}
            let allowed=tx.query_one_raw(stmt("SELECT 1 FROM pharos_agent_registry.agents a JOIN pharos_agent_registry.capabilities c ON c.tenant_id=a.tenant_id AND c.agent_id=a.agent_id AND c.capability='channel.post' JOIN pharos_agent_registry.channel_memberships m ON m.tenant_id=a.tenant_id AND m.agent_id=a.agent_id AND m.channel_id=$3 JOIN pharos_business.channels ch ON ch.tenant_id=a.tenant_id AND ch.channel_id=$3 AND NOT ch.deleted WHERE a.tenant_id=$1 AND a.agent_id=$2 AND a.token_digest=$4 AND NOT a.revoked AND a.expires_at>clock_timestamp() AND a.owner_principal=$5 AND a.owner_membership=$6 AND m.active FOR SHARE OF a,m",vec![self.tenant.clone().into(),ag.agent.clone().into(),ch.into(),digest.to_vec().into(),ag.owner.clone().into(),ag.membership.clone().into()])).await.map_err(|_|Error::Unavailable)?;
            if allowed.is_none(){return Err(Error::Denied)}
            let scope=format!("agent:{}:{}:{ch}",ag.agent.len(),ag.agent);let fp=fingerprint(&["send","",body]);
            let receipt=Actor{principal:ag.owner.clone(),membership:ag.membership.clone()};
            let id=if let Some(id)=self.replay(tx,&receipt,"send",&scope,key,&fp).await? {id} else {
                let cursor=self.reserve_event(tx,ch).await?;let id=uuid::Uuid::new_v4().to_string();
                tx.execute_raw(stmt("INSERT INTO pharos_business.messages(tenant_id,channel_id,message_id,thread_id,body,author_principal,author_membership,author_kind,author_actor_id,author_session_ref,commit_cursor,reply_id) VALUES($1,$2,$3,NULL,$4,$5,$6,'agent',$7,$8,$9,NULL)",vec![self.tenant.clone().into(),ch.into(),id.clone().into(),body.into(),ag.owner.clone().into(),ag.membership.clone().into(),ag.agent.clone().into(),ag.session_ref.clone().into(),cursor.into()])).await.map_err(|_|Error::Unavailable)?;
                self.record(tx,&receipt,"send",&scope,key,&fp,&id).await?;self.event_at(tx,&receipt,ch,cursor,"channel_message_posted",&id).await?;id
            };
            let row=tx.query_one_raw(stmt("SELECT message_id,channel_id,body,author_kind,author_actor_id,author_principal,author_session_ref,reply_id,floor(extract(epoch FROM created_at)*1000)::bigint AS created_at_ms FROM pharos_business.messages WHERE tenant_id=$1 AND channel_id=$2 AND message_id=$3 AND thread_id IS NULL",vec![self.tenant.clone().into(),ch.into(),id.into()])).await.map_err(|_|Error::Unavailable)?.ok_or(Error::Unavailable)?;decode(&row)
        })
    }

    /// Recover only the current principal/member's receipt in this exact channel.
    pub(in crate::business) async fn channel_request_checked(&self,a:&Actor,ch:&str,key:&str)->Result<Option<ChannelMessage>> {
        if !valid(ch)||!valid(key){return Err(Error::Invalid)}
        with_tx!(self,tx,{
            self.authorize(tx,a).await?;self.channel(tx,a,ch).await?;
            let scope=format!("{}:{ch}",ch.len());
            let row=tx.query_one_raw(stmt("SELECT m.message_id,m.channel_id,m.body,m.author_kind,m.author_actor_id,m.author_principal,m.author_session_ref,m.reply_id,floor(extract(epoch FROM m.created_at)*1000)::bigint AS created_at_ms FROM pharos_business.receipts r JOIN pharos_business.messages m ON m.tenant_id=r.tenant_id AND m.message_id=r.object_id AND m.channel_id=$4 AND m.thread_id IS NULL WHERE r.tenant_id=$1 AND r.principal_id=$2 AND r.membership_id=$3 AND r.operation='send' AND r.scope=$5 AND r.request_key=$6",vec![self.tenant.clone().into(),a.principal.clone().into(),a.membership.clone().into(),ch.into(),scope.into(),key.into()])).await.map_err(|_|Error::Unavailable)?;
            row.as_ref().map(decode).transpose()
        })
    }

}
