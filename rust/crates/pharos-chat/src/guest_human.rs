//! Human guests have independently authenticated cookie identities and grants.
use crate::guest_channel::{GuestMessage, GuestMessagePage, GuestThread, GuestThreadPage};
use crate::{ChatActor, ChatActorKind, ChatError, SqliteChatStore};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
type Result<T> = std::result::Result<T, ChatError>;
fn missing() -> ChatError {
    ChatError::NotFound("human guest".into())
}
fn conflict() -> ChatError {
    ChatError::Conflict("human guest grant or operation changed".into())
}
fn invalid() -> ChatError {
    ChatError::InvalidRequest("human guest".into())
}
fn valid(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max
}
fn now() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| ChatError::Store(e.to_string()))?
        .as_secs() as i64)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanGuestIdentity {
    pub home_tenant_id: String,
    pub principal_id: String,
    pub membership_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanGuestPrincipal {
    pub identity: HumanGuestIdentity,
    pub grant_id: String,
    pub epoch: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanInviteSpec {
    pub channel_id: String,
    pub identity: HumanGuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HumanGuestInvite {
    pub id: String,
    pub channel_id: String,
    pub issuer_principal_id: String,
    pub issuer_membership_id: String,
    pub identity: HumanGuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
    pub status: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HumanGuestGrant {
    pub id: String,
    pub invite_id: String,
    pub channel_id: String,
    pub issuer_principal_id: String,
    pub issuer_membership_id: String,
    pub identity: HumanGuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
    pub cut: i64,
    pub epoch: i64,
    pub status: String,
}
fn identity_ok(i: &HumanGuestIdentity) -> bool {
    [&i.home_tenant_id, &i.principal_id, &i.membership_id]
        .iter()
        .all(|v| valid(v, 256))
}
fn owner(c: &rusqlite::Connection, a: &ChatActor, ch: &str) -> Result<()> {
    if a.kind != ChatActorKind::User {
        return Err(missing());
    }
    let yes:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM hosted_channel_owners o JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE o.channel_id=?1 AND o.member_id=?2 AND m.deleted=0 AND c.deleted=0)",params![ch,a.member_key()],|r|r.get(0))?;
    if yes { Ok(()) } else { Err(missing()) }
}
fn invite(c: &rusqlite::Connection, id: &str) -> Result<HumanGuestInvite> {
    c.query_row("SELECT id,channel_id,issuer_principal_id,issuer_membership_id,home_tenant_id,principal_id,membership_id,can_read,can_post,expires_at,history_mode,status FROM guest_human_invites WHERE id=?1",[id],|r|Ok(HumanGuestInvite{id:r.get(0)?,channel_id:r.get(1)?,issuer_principal_id:r.get(2)?,issuer_membership_id:r.get(3)?,identity:HumanGuestIdentity{home_tenant_id:r.get(4)?,principal_id:r.get(5)?,membership_id:r.get(6)?},read:r.get(7)?,post:r.get(8)?,expires_at:r.get(9)?,history_mode:r.get(10)?,status:r.get(11)?})).optional()?.ok_or_else(missing)
}
fn grant(c: &rusqlite::Connection, id: &str) -> Result<HumanGuestGrant> {
    c.query_row("SELECT id,invite_id,channel_id,issuer_principal_id,issuer_membership_id,home_tenant_id,principal_id,membership_id,can_read,can_post,expires_at,history_mode,cut,epoch,status FROM guest_human_grants WHERE id=?1",[id],|r|Ok(HumanGuestGrant{id:r.get(0)?,invite_id:r.get(1)?,channel_id:r.get(2)?,issuer_principal_id:r.get(3)?,issuer_membership_id:r.get(4)?,identity:HumanGuestIdentity{home_tenant_id:r.get(5)?,principal_id:r.get(6)?,membership_id:r.get(7)?},read:r.get(8)?,post:r.get(9)?,expires_at:r.get(10)?,history_mode:r.get(11)?,cut:r.get(12)?,epoch:r.get(13)?,status:r.get(14)?})).optional()?.ok_or_else(missing)
}
fn authorize(
    c: &rusqlite::Connection,
    p: &HumanGuestPrincipal,
    write: bool,
) -> Result<HumanGuestGrant> {
    let g = grant(c, &p.grant_id)?;
    let active:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM guest_human_grants g JOIN hosted_channel_owners o ON o.channel_id=g.channel_id AND o.member_id=g.issuer_member_key JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE g.id=?1 AND m.deleted=0 AND c.deleted=0)",[&p.grant_id],|r|r.get(0))?;
    if !active
        || g.identity != p.identity
        || g.epoch != p.epoch
        || g.status != "active"
        || g.expires_at <= now()?
        || (write && !g.post)
        || (!write && !g.read)
    {
        return Err(missing());
    }
    Ok(g)
}
fn discovery(
    c: &rusqlite::Connection,
    home: &str,
    kind: &str,
    id: &str,
    revision: i64,
    payload: &str,
) -> Result<()> {
    let host: String = c.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
        r.get(0)
    })?;
    let (channel, identity) = match kind {
        "invited" | "invitation_revoked" | "declined" => {
            let v: HumanGuestInvite = serde_json::from_str(payload)?;
            (v.channel_id, v.identity)
        }
        "accepted" | "revoked" => {
            let v: HumanGuestGrant = serde_json::from_str(payload)?;
            (v.channel_id, v.identity)
        }
        _ => return Err(invalid()),
    };
    if identity.home_tenant_id != home {
        return Err(conflict());
    }
    let event_id = Uuid::new_v4().to_string();
    c.execute("INSERT INTO guest_discovery_outbox(event_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload) VALUES(?1,?2,?3,'human',?4,?5,?6,?7)",params![event_id,host,home,id,revision,kind,payload])?;
    crate::guest_discovery_fair::register_event(
        c,
        &event_id,
        home,
        &channel,
        "human",
        &identity.principal_id,
        &identity.membership_id,
        None,
    )?;
    Ok(())
}
impl SqliteChatStore {
    pub fn human_guest_invite_record(&self, id: &str) -> Result<HumanGuestInvite> {
        let c = self.lock()?;
        invite(&c, id)
    }
    pub fn human_guest_grant_record(&self, id: &str) -> Result<HumanGuestGrant> {
        let c = self.lock()?;
        grant(&c, id)
    }
    pub fn human_guest_invite(
        &self,
        a: &ChatActor,
        s: &HumanInviteSpec,
        key: &str,
    ) -> Result<HumanGuestInvite> {
        if !valid(key, 256) || !identity_ok(&s.identity) || !valid(&s.channel_id, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner(&tx, a, &s.channel_id)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT id FROM guest_human_invites WHERE issuer_member_key=?1 AND create_key=?2",
                params![a.member_key(), key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = old {
            let v = invite(&tx, &id)?;
            if v.channel_id != s.channel_id
                || v.identity != s.identity
                || v.read != s.read
                || v.post != s.post
                || v.expires_at != s.expires_at
                || v.history_mode != s.history_mode
            {
                return Err(conflict());
            }
            return Ok(v);
        }
        let home: String =
            tx.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
                r.get(0)
            })?;
        if home == s.identity.home_tenant_id
            || !s.read
            || s.expires_at <= now()?
            || !matches!(s.history_mode.as_str(), "all" | "from_accept")
        {
            return Err(invalid());
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO guest_human_invites VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'pending',?13)",params![id,s.channel_id,a.member_key(),a.actor_id,a.membership_instance,s.identity.home_tenant_id,s.identity.principal_id,s.identity.membership_id,s.read,s.post,s.expires_at,s.history_mode,key])?;
        let out = invite(&tx, &id)?;
        discovery(
            &tx,
            &out.identity.home_tenant_id,
            "invited",
            &id,
            1,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_accept(
        &self,
        i: &HumanGuestIdentity,
        id: &str,
        key: &str,
    ) -> Result<HumanGuestGrant> {
        if !identity_ok(i) || !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let v = invite(&tx, id)?;
        if &v.identity != i {
            return Err(missing());
        }
        let old: Option<(String, String)> = tx
            .query_row(
                "SELECT id,accept_key FROM guest_human_grants WHERE invite_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((gid, old_key)) = old {
            if old_key != key {
                return Err(conflict());
            }
            let g = grant(&tx, &gid)?;
            return authorize(
                &tx,
                &HumanGuestPrincipal {
                    identity: i.clone(),
                    grant_id: gid,
                    epoch: g.epoch,
                },
                false,
            );
        }
        let current:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM guest_human_invites i JOIN hosted_channel_owners o ON o.channel_id=i.channel_id AND o.member_id=i.issuer_member_key JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE i.id=?1 AND m.deleted=0 AND c.deleted=0)",[id],|r|r.get(0))?;
        if !current || v.status != "pending" || v.expires_at <= now()? {
            return Err(missing());
        }
        let cut: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sequence),0) FROM guest_provenance",
            [],
            |r| r.get(0),
        )?;
        let gid = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO guest_human_grants SELECT ?1,id,channel_id,issuer_member_key,issuer_principal_id,issuer_membership_id,home_tenant_id,principal_id,membership_id,can_read,can_post,expires_at,history_mode,?2,1,'active',?3 FROM guest_human_invites WHERE id=?4",params![gid,cut,key,id])?;
        tx.execute(
            "UPDATE guest_human_invites SET status='accepted' WHERE id=?1",
            [id],
        )?;
        let out = grant(&tx, &gid)?;
        discovery(
            &tx,
            &out.identity.home_tenant_id,
            "accepted",
            &out.invite_id,
            2,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_revoke(&self, a: &ChatActor, id: &str, epoch: i64) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = grant(&tx, id)?;
        owner(&tx, a, &g.channel_id)?;
        if g.issuer_principal_id != a.actor_id || g.issuer_membership_id != a.membership_instance {
            return Err(missing());
        }
        if g.status == "revoked" && g.epoch == epoch + 1 {
            return Ok(());
        }
        if g.status != "active" || g.epoch != epoch {
            return Err(conflict());
        }
        tx.execute(
            "UPDATE guest_human_grants SET status='revoked',epoch=epoch+1 WHERE id=?1",
            [id],
        )?;
        tx.execute(
            "UPDATE guest_human_invites SET status='revoked' WHERE id=?1",
            [&g.invite_id],
        )?;
        let out = grant(&tx, id)?;
        discovery(
            &tx,
            &g.identity.home_tenant_id,
            "revoked",
            &g.invite_id,
            3,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn human_guest_validate(&self, p: &HumanGuestPrincipal) -> Result<HumanGuestGrant> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        tx.commit()?;
        Ok(g)
    }
}
fn visible(
    c: &rusqlite::Connection,
    g: &HumanGuestGrant,
    kind: &str,
    id: &str,
) -> Result<Option<i64>> {
    let seq:Option<i64>=c.query_row("SELECT sequence FROM guest_provenance WHERE kind=?1 AND object_id=?2 AND channel_id=?3",params![kind,id,g.channel_id],|r|r.get(0)).optional()?;
    Ok(seq.filter(|v| g.history_mode == "all" || *v > g.cut))
}
fn thread_visible(c: &rusqlite::Connection, g: &HumanGuestGrant, id: &str) -> Result<()> {
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2)",
        params![id, g.channel_id],
        |r| r.get(0),
    )?;
    if !exists || visible(c, g, "thread", id)?.is_none() {
        return Err(missing());
    }
    Ok(())
}
fn cursor(
    c: &rusqlite::Connection,
    g: &HumanGuestGrant,
    kind: &str,
    id: Option<&str>,
    thread: Option<&str>,
) -> Result<i64> {
    let Some(id) = id else { return Ok(0) };
    let seq = visible(c, g, kind, id)?.ok_or_else(missing)?;
    if kind == "message" {
        let same:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3)",params![id,g.channel_id,thread],|r|r.get(0))?;
        if !same {
            return Err(missing());
        }
    }
    Ok(seq)
}
fn message(c: &rusqlite::Connection, g: &HumanGuestGrant, id: &str) -> Result<GuestMessage> {
    if visible(c, g, "message", id)?.is_none() {
        return Err(missing());
    }
    let (thread,text,reply):(Option<String>,String,Option<String>)=c.query_row("SELECT thread_id,text,reply_to_message_id FROM chat_messages WHERE id=?1 AND channel_id=?2",params![id,g.channel_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or_else(missing)?;
    if let Some(t) = thread.as_deref() {
        thread_visible(c, g, t)?
    }
    let reply_to = if let Some(r) = reply {
        let same:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3)",params![r,g.channel_id,thread],|r|r.get(0))?;
        if same && visible(c, g, "message", &r)?.is_some() {
            Some(r)
        } else {
            None
        }
    } else {
        None
    };
    let agent:Option<(String,String,String)>=c.query_row("SELECT home_tenant_id,agent_id,owner_principal_id FROM guest_message_authors WHERE message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let human:Option<(String,String)>=c.query_row("SELECT home_tenant_id,principal_id FROM guest_human_message_authors WHERE message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let local:Option<(String,String,String)>=c.query_row("SELECT a.kind,a.actor_id,a.owner_principal_id FROM hosted_message_authors m JOIN hosted_actors a ON a.member_key=m.member_key WHERE m.message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let (kind, home, agent_id, principal) = match (agent, human, local) {
        (Some((h, a, o)), None, None) => ("guest_agent", Some(h), Some(a), Some(o)),
        (None, Some((h, p)), None) => ("guest_human", Some(h), None, Some(p)),
        (None, None, Some((k, a, o))) if k == "agent" => ("local_agent", None, Some(a), Some(o)),
        (None, None, Some((k, a, _))) if k == "user" => ("local_user", None, None, Some(a)),
        (None, None, None) => ("unknown", None, None, None),
        _ => return Err(ChatError::Store("ambiguous guest author".into())),
    };
    Ok(GuestMessage {
        id: id.into(),
        channel_id: g.channel_id.clone(),
        thread_id: thread,
        text,
        reply_to,
        author_kind: kind.into(),
        author_home_tenant: home,
        author_agent_id: agent_id,
        author_principal_id: principal,
    })
}
fn operation(
    c: &rusqlite::Connection,
    g: &HumanGuestGrant,
    key: &str,
    kind: &str,
    payload: &str,
) -> Result<Option<String>> {
    if !valid(key, 256) {
        return Err(invalid());
    }
    let old: Option<(String, String, String)> = c
        .query_row(
            "SELECT kind,payload,result_id FROM guest_operations WHERE grant_id=?1 AND key=?2",
            params![g.id, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match old {
        None => Ok(None),
        Some((k, p, id)) if k == kind && p == payload => Ok(Some(id)),
        _ => Err(conflict()),
    }
}
fn record(
    c: &rusqlite::Connection,
    g: &HumanGuestGrant,
    key: &str,
    kind: &str,
    payload: &str,
    id: &str,
) -> Result<()> {
    c.execute(
        "INSERT INTO guest_operations VALUES(?1,?2,?3,?4,?5)",
        params![g.id, key, kind, payload, id],
    )?;
    Ok(())
}
fn event(c: &rusqlite::Connection, g: &HumanGuestGrant, kind: &str, id: &str) -> Result<()> {
    let origin = format!("guest-human-grant:{}:{}", g.id, g.epoch);
    c.execute("INSERT INTO hosted_outbox(channel_id,event_kind,entity_id,origin_actor,created_at) VALUES(?1,?2,?3,?4,?5)",params![g.channel_id,kind,id,origin,now()?])?;
    let seq = c.last_insert_rowid();
    c.execute(
        "INSERT INTO guest_event_origins VALUES(?1,?2,'human',?3,?4,?5,?6)",
        params![seq, g.channel_id, g.id, g.epoch, kind, id],
    )?;
    Ok(())
}
impl SqliteChatStore {
    pub fn human_guest_threads(
        &self,
        p: &HumanGuestPrincipal,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestThreadPage> {
        if !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        let after = cursor(&tx, &g, "thread", after, None)?;
        let rows: Vec<(i64, String, String)> = {
            let mut q=tx.prepare("SELECT p.sequence,t.id,t.title FROM guest_provenance p JOIN chat_threads t ON t.id=p.object_id AND t.channel_id=p.channel_id WHERE p.kind='thread' AND p.channel_id=?1 AND p.sequence>?2 AND (?3='all' OR p.sequence>?4) ORDER BY p.sequence LIMIT ?5")?;
            let v = q
                .query_map(
                    params![g.channel_id, after, g.history_mode, g.cut, limit],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let next_cursor = rows.last().map(|x| x.1.clone());
        let threads = rows
            .into_iter()
            .map(|(_, id, title)| GuestThread {
                id,
                channel_id: g.channel_id.clone(),
                title,
            })
            .collect();
        tx.commit()?;
        Ok(GuestThreadPage {
            threads,
            next_cursor,
        })
    }
    pub fn human_guest_messages(
        &self,
        p: &HumanGuestPrincipal,
        thread: Option<&str>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestMessagePage> {
        if !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        if let Some(t) = thread {
            thread_visible(&tx, &g, t)?
        }
        let after = cursor(&tx, &g, "message", after, thread)?;
        let rows: Vec<(i64, String)> = {
            let mut q=tx.prepare("SELECT p.sequence,m.id FROM guest_provenance p JOIN chat_messages m ON m.id=p.object_id AND m.channel_id=p.channel_id WHERE p.kind='message' AND p.channel_id=?1 AND m.thread_id IS ?2 AND p.sequence>?3 AND (?4='all' OR p.sequence>?5) ORDER BY p.sequence LIMIT ?6")?;
            let v = q
                .query_map(
                    params![g.channel_id, thread, after, g.history_mode, g.cut, limit],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let next_cursor = rows.last().map(|x| x.1.clone());
        let messages = rows
            .iter()
            .map(|(_, id)| message(&tx, &g, id))
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(GuestMessagePage {
            messages,
            next_cursor,
        })
    }
    pub fn human_guest_create_thread(
        &self,
        p: &HumanGuestPrincipal,
        title: &str,
        key: &str,
    ) -> Result<GuestThread> {
        if !valid(title, 4096) {
            return Err(invalid());
        }
        let payload = serde_json::json!({"title":title}).to_string();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, true)?;
        if let Some(id) = operation(&tx, &g, key, "thread", &payload)? {
            thread_visible(&tx, &g, &id)?;
            let title: String =
                tx.query_row("SELECT title FROM chat_threads WHERE id=?1", [&id], |r| {
                    r.get(0)
                })?;
            return Ok(GuestThread {
                id,
                channel_id: g.channel_id,
                title,
            });
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO chat_threads(id,channel_id,title,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",params![id,g.channel_id,title,now()?])?;
        record(&tx, &g, key, "thread", &payload, &id)?;
        event(&tx, &g, "guest_thread_created", &id)?;
        tx.commit()?;
        Ok(GuestThread {
            id,
            channel_id: g.channel_id,
            title: title.into(),
        })
    }
    pub fn human_guest_send(
        &self,
        p: &HumanGuestPrincipal,
        thread: Option<&str>,
        text: &str,
        reply_to: Option<&str>,
        key: &str,
    ) -> Result<GuestMessage> {
        if !valid(text, 16384) {
            return Err(invalid());
        }
        let payload =
            serde_json::json!({"thread":thread,"text":text,"replyTo":reply_to}).to_string();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, true)?;
        if let Some(t) = thread {
            thread_visible(&tx, &g, t)?;
            let open: bool = tx.query_row(
                "SELECT status='open' FROM chat_threads WHERE id=?1",
                [t],
                |r| r.get(0),
            )?;
            if !open {
                return Err(conflict());
            }
        }
        if let Some(id) = operation(&tx, &g, key, "message", &payload)? {
            return message(&tx, &g, &id);
        }
        if let Some(id) = reply_to {
            let old = message(&tx, &g, id)?;
            if old.thread_id.as_deref() != thread {
                return Err(missing());
            }
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO chat_messages(id,channel_id,thread_id,author_member_id,author_nick,text,ts,reply_to_message_id) VALUES(?1,?2,?3,NULL,?4,?5,?6,?7)",params![id,g.channel_id,thread,p.identity.principal_id,text,now()?,reply_to])?;
        tx.execute(
            "INSERT INTO guest_human_message_authors VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                id,
                p.identity.home_tenant_id,
                p.identity.principal_id,
                p.identity.membership_id,
                g.id,
                g.epoch
            ],
        )?;
        record(&tx, &g, key, "message", &payload, &id)?;
        let entity = thread
            .map(|t| format!("{t}:{id}"))
            .unwrap_or_else(|| id.clone());
        event(
            &tx,
            &g,
            if thread.is_some() {
                "guest_message_posted"
            } else {
                "guest_channel_message_posted"
            },
            &entity,
        )?;
        let out = message(&tx, &g, &id)?;
        tx.commit()?;
        Ok(out)
    }
}
impl SqliteChatStore {
    pub fn human_guest_invite_by_key(
        &self,
        a: &ChatActor,
        ch: &str,
        key: &str,
    ) -> Result<Option<HumanGuestInvite>> {
        if !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner(&tx, a, ch)?;
        let id:Option<String>=tx.query_row("SELECT id FROM guest_human_invites WHERE channel_id=?1 AND issuer_member_key=?2 AND create_key=?3",params![ch,a.member_key(),key],|r|r.get(0)).optional()?;
        let out = id.map(|id| invite(&tx, &id)).transpose()?;
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_accept_by_key(
        &self,
        i: &HumanGuestIdentity,
        invite_id: &str,
        key: &str,
    ) -> Result<Option<HumanGuestGrant>> {
        if !identity_ok(i) || !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if &invite(&tx, invite_id)?.identity != i {
            return Err(missing());
        }
        let id: Option<String> = tx
            .query_row(
                "SELECT id FROM guest_human_grants WHERE invite_id=?1 AND accept_key=?2",
                params![invite_id, key],
                |r| r.get(0),
            )
            .optional()?;
        let out = id.map(|id| grant(&tx, &id)).transpose()?;
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_thread_by_key(
        &self,
        p: &HumanGuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestThread>> {
        if !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT kind,result_id FROM guest_operations WHERE grant_id=?1 AND key=?2",
                params![g.id, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let out = match row {
            None => None,
            Some((kind, id)) if kind == "thread" => {
                thread_visible(&tx, &g, &id)?;
                let title: String =
                    tx.query_row("SELECT title FROM chat_threads WHERE id=?1", [&id], |r| {
                        r.get(0)
                    })?;
                Some(GuestThread {
                    id,
                    channel_id: g.channel_id,
                    title,
                })
            }
            Some(_) => return Err(conflict()),
        };
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_message_by_key(
        &self,
        p: &HumanGuestPrincipal,
        key: &str,
    ) -> Result<Option<GuestMessage>> {
        if !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT kind,result_id FROM guest_operations WHERE grant_id=?1 AND key=?2",
                params![g.id, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let out = match row {
            None => None,
            Some((kind, id)) if kind == "message" => Some(message(&tx, &g, &id)?),
            Some(_) => return Err(conflict()),
        };
        tx.commit()?;
        Ok(out)
    }
    pub fn human_guest_invites_for_channel(
        &self,
        a: &ChatActor,
        ch: &str,
    ) -> Result<Vec<HumanGuestInvite>> {
        let c = self.lock()?;
        owner(&c, a, ch)?;
        let mut q =
            c.prepare("SELECT id FROM guest_human_invites WHERE channel_id=?1 ORDER BY rowid")?;
        let ids = q
            .query_map([ch], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| invite(&c, id)).collect()
    }
    pub fn human_guest_grants_for_channel(
        &self,
        a: &ChatActor,
        ch: &str,
    ) -> Result<Vec<HumanGuestGrant>> {
        let c = self.lock()?;
        owner(&c, a, ch)?;
        let mut q =
            c.prepare("SELECT id FROM guest_human_grants WHERE channel_id=?1 ORDER BY rowid")?;
        let ids = q
            .query_map([ch], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| grant(&c, id)).collect()
    }
    pub fn human_guest_grants_for_home(
        &self,
        i: &HumanGuestIdentity,
    ) -> Result<Vec<HumanGuestGrant>> {
        if !identity_ok(i) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut q=tx.prepare("SELECT id FROM guest_human_grants WHERE home_tenant_id=?1 AND principal_id=?2 AND membership_id=?3 ORDER BY rowid")?;
            let v = q
                .query_map(
                    params![i.home_tenant_id, i.principal_id, i.membership_id],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let mut out = Vec::new();
        for id in ids {
            let g = grant(&tx, &id)?;
            let p = HumanGuestPrincipal {
                identity: i.clone(),
                grant_id: id,
                epoch: g.epoch,
            };
            match authorize(&tx, &p, false) {
                Ok(g) => out.push(g),
                Err(ChatError::NotFound(_)) => (),
                Err(e) => return Err(e),
            }
        }
        tx.commit()?;
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConversationRef;
    fn actor() -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: "host-owner".into(),
            owner_principal_id: "host-owner".into(),
            membership_instance: "host-membership".into(),
            session_ref: None,
        }
    }
    fn identity() -> HumanGuestIdentity {
        HumanGuestIdentity {
            home_tenant_id: "home-b".into(),
            principal_id: "guest-human".into(),
            membership_id: "human-membership".into(),
        }
    }
    #[test]
    fn independent_human_grant_filters_history_and_preserves_author() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteChatStore::initialize_tenant(&dir.path().join("db"), "host-a").unwrap();
        let owner = actor();
        let channel = store
            .hosted_create_channel(&owner, "Shared", "channel")
            .unwrap()
            .channel_id;
        let old = store
            .hosted_create_thread(&owner, &channel, "Old", "old")
            .unwrap()
            .thread_id;
        let spec = HumanInviteSpec {
            channel_id: channel.clone(),
            identity: identity(),
            read: true,
            post: true,
            expires_at: now().unwrap() + 3600,
            history_mode: "from_accept".into(),
        };
        let invite = store.human_guest_invite(&owner, &spec, "invite").unwrap();
        let g = store
            .human_guest_accept(&identity(), &invite.id, "accept")
            .unwrap();
        let p = HumanGuestPrincipal {
            identity: identity(),
            grant_id: g.id.clone(),
            epoch: g.epoch,
        };
        assert!(
            store
                .human_guest_messages(&p, Some(&old), None, 10)
                .is_err()
        );
        let thread = store
            .human_guest_create_thread(&p, "New", "thread")
            .unwrap();
        let msg = store
            .human_guest_send(&p, Some(&thread.id), "Hello", None, "send")
            .unwrap();
        assert_eq!(msg.author_kind, "guest_human");
        assert_eq!(msg.author_principal_id.as_deref(), Some("guest-human"));
        assert_eq!(
            store
                .human_guest_send(&p, Some(&thread.id), "Hello", None, "send")
                .unwrap(),
            msg
        );
        let host = store
            .hosted_messages(&owner, &ConversationRef::thread(&channel, &thread.id))
            .unwrap();
        assert_eq!(host[0].author.kind, ChatActorKind::User);
        assert_eq!(
            host[0].author.origin,
            crate::HostedAuthorOrigin::Guest {
                home_tenant_id: "home-b".into()
            }
        );
        store.human_guest_revoke(&owner, &g.id, g.epoch).unwrap();
        assert!(store.human_guest_threads(&p, None, 10).is_err());
        assert_eq!(
            store
                .hosted_messages(&owner, &ConversationRef::thread(&channel, &thread.id))
                .unwrap()
                .len(),
            1
        );
    }
}
impl SqliteChatStore {
    /// Navigation candidates only. Caller must revalidate every candidate with A.
    pub fn human_guest_discovery_for_identity(
        &self,
        identity: &HumanGuestIdentity,
        after: Option<&str>,
        limit: u32,
    ) -> Result<crate::guest_channel::GuestDiscoveryPage> {
        if !identity_ok(identity) || !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(cursor) = after {
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM guest_discovery_projection WHERE projection_id=?1 AND home_tenant_id=?2 AND subject_kind='human' AND recipient_principal_id=?3 AND recipient_membership_id=?4 AND recipient_agent_id='')",params![cursor,identity.home_tenant_id,identity.principal_id,identity.membership_id],|r|r.get(0))?;
            if !exists {
                return Err(missing());
            }
        }
        let rows: Vec<(String, crate::guest_channel::GuestDiscoveryItem)> = {
            let mut q=tx.prepare("SELECT projection_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload FROM guest_discovery_projection WHERE home_tenant_id=?1 AND subject_kind='human' AND recipient_principal_id=?2 AND recipient_membership_id=?3 AND recipient_agent_id='' AND (?4 IS NULL OR projection_id>?4) ORDER BY projection_id LIMIT ?5")?;
            let v = q
                .query_map(
                    params![
                        identity.home_tenant_id,
                        identity.principal_id,
                        identity.membership_id,
                        after,
                        limit
                    ],
                    |r| {
                        Ok((
                            r.get(0)?,
                            crate::guest_channel::GuestDiscoveryItem {
                                host_tenant_id: r.get(1)?,
                                home_tenant_id: r.get(2)?,
                                subject_kind: r.get(3)?,
                                invite_id: r.get(4)?,
                                revision: r.get(5)?,
                                kind: r.get(6)?,
                                payload: r.get(7)?,
                            },
                        ))
                    },
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let next_cursor = rows.last().map(|v| v.0.clone());
        let items = rows.into_iter().map(|(_, v)| v).collect();
        tx.commit()?;
        Ok(crate::guest_channel::GuestDiscoveryPage { items, next_cursor })
    }
}
impl SqliteChatStore {
    pub fn human_guest_revoke_invite(&self, actor: &ChatActor, id: &str) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let v = invite(&tx, id)?;
        owner(&tx, actor, &v.channel_id)?;
        if v.issuer_principal_id != actor.actor_id
            || v.issuer_membership_id != actor.membership_instance
        {
            return Err(missing());
        }
        if v.status == "revoked" {
            return Ok(());
        }
        if v.status != "pending" {
            return Err(conflict());
        }
        tx.execute(
            "UPDATE guest_human_invites SET status='revoked' WHERE id=?1",
            [id],
        )?;
        let out = invite(&tx, id)?;
        discovery(
            &tx,
            &v.identity.home_tenant_id,
            "invitation_revoked",
            id,
            2,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn human_guest_decline_invite(
        &self,
        identity: &HumanGuestIdentity,
        id: &str,
    ) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let v = invite(&tx, id)?;
        if &v.identity != identity {
            return Err(missing());
        }
        if v.status == "declined" {
            return Ok(());
        }
        if v.status != "pending" {
            return Err(conflict());
        }
        tx.execute(
            "UPDATE guest_human_invites SET status='declined' WHERE id=?1",
            [id],
        )?;
        let out = invite(&tx, id)?;
        discovery(
            &tx,
            &v.identity.home_tenant_id,
            "declined",
            id,
            2,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(())
    }
}
