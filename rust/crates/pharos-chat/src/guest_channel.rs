//! Hosted guest Channels. Guest identity is never a local ChatActor.
use crate::{ChatActor, ChatActorKind, ChatError, SqliteChatStore};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

type Result<T> = std::result::Result<T, ChatError>;
/// Added only by explicit tenant v2->v3 migration or fresh v3 initialization.
pub const SCHEMA: &str = r#"
CREATE TABLE guest_provenance (sequence INTEGER PRIMARY KEY AUTOINCREMENT, channel_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('thread','message')), object_id TEXT NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('created','legacy_migration')), migration_id TEXT, UNIQUE(kind,object_id), CHECK((origin='created' AND migration_id IS NULL) OR (origin='legacy_migration' AND migration_id IS NOT NULL))) STRICT;
CREATE TRIGGER guest_provenance_no_update BEFORE UPDATE ON guest_provenance BEGIN SELECT RAISE(ABORT,'immutable provenance'); END;
CREATE TRIGGER guest_provenance_no_delete BEFORE DELETE ON guest_provenance BEGIN SELECT RAISE(ABORT,'immutable provenance'); END;
CREATE TRIGGER guest_provenance_thread AFTER INSERT ON chat_threads BEGIN INSERT INTO guest_provenance(channel_id,kind,object_id,origin) VALUES(NEW.channel_id,'thread',NEW.id,'created'); END;
CREATE TRIGGER guest_provenance_message AFTER INSERT ON chat_messages BEGIN INSERT INTO guest_provenance(channel_id,kind,object_id,origin) VALUES(NEW.channel_id,'message',NEW.id,'created'); END;
CREATE TRIGGER guest_thread_identity_immutable BEFORE UPDATE OF id,channel_id ON chat_threads WHEN NEW.id IS NOT OLD.id OR NEW.channel_id IS NOT OLD.channel_id BEGIN SELECT RAISE(ABORT,'immutable thread identity'); END;
CREATE TRIGGER guest_message_identity_immutable BEFORE UPDATE OF id,channel_id,thread_id ON chat_messages WHEN NEW.id IS NOT OLD.id OR NEW.channel_id IS NOT OLD.channel_id OR NEW.thread_id IS NOT OLD.thread_id BEGIN SELECT RAISE(ABORT,'immutable message identity'); END;
CREATE TABLE guest_invites (id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),issuer_member_key TEXT NOT NULL,issuer_principal_id TEXT NOT NULL,issuer_membership_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,agent_id TEXT NOT NULL,owner_principal_id TEXT NOT NULL,owner_membership_id TEXT NOT NULL,can_read INTEGER NOT NULL,can_post INTEGER NOT NULL,expires_at INTEGER NOT NULL,history_mode TEXT NOT NULL CHECK(history_mode IN ('all','from_accept')),status TEXT NOT NULL CHECK(status IN ('pending','accepted','revoked','declined')),create_key TEXT NOT NULL,UNIQUE(issuer_member_key,create_key)) STRICT;
CREATE TABLE guest_channel_grants (id TEXT PRIMARY KEY NOT NULL,invite_id TEXT NOT NULL UNIQUE REFERENCES guest_invites(id),channel_id TEXT NOT NULL REFERENCES channels(id),issuer_member_key TEXT NOT NULL,issuer_principal_id TEXT NOT NULL,issuer_membership_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,agent_id TEXT NOT NULL,owner_principal_id TEXT NOT NULL,owner_membership_id TEXT NOT NULL,can_read INTEGER NOT NULL,can_post INTEGER NOT NULL,expires_at INTEGER NOT NULL,history_mode TEXT NOT NULL CHECK(history_mode IN ('all','from_accept')),cut INTEGER NOT NULL,epoch INTEGER NOT NULL,status TEXT NOT NULL CHECK(status IN ('active','revoked')),accept_key TEXT NOT NULL) STRICT;
CREATE TABLE guest_message_authors (message_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_messages(id),home_tenant_id TEXT NOT NULL,agent_id TEXT NOT NULL,owner_principal_id TEXT NOT NULL,owner_membership_id TEXT NOT NULL,grant_id TEXT NOT NULL,grant_epoch INTEGER NOT NULL) STRICT;
CREATE TABLE guest_event_origins (event_sequence INTEGER PRIMARY KEY NOT NULL, channel_id TEXT NOT NULL, subject_kind TEXT NOT NULL CHECK(subject_kind IN ('agent','human')), grant_id TEXT NOT NULL, grant_epoch INTEGER NOT NULL, kind TEXT NOT NULL, entity_id TEXT NOT NULL) STRICT;
CREATE TRIGGER guest_event_no_update BEFORE UPDATE ON guest_event_origins BEGIN SELECT RAISE(ABORT,'immutable guest event'); END;
CREATE TRIGGER guest_event_no_delete BEFORE DELETE ON guest_event_origins BEGIN SELECT RAISE(ABORT,'immutable guest event'); END;
CREATE TRIGGER guest_author_no_update BEFORE UPDATE ON guest_message_authors BEGIN SELECT RAISE(ABORT,'immutable guest author'); END;
CREATE TRIGGER guest_author_no_delete BEFORE DELETE ON guest_message_authors BEGIN SELECT RAISE(ABORT,'immutable guest author'); END;
CREATE TABLE guest_operations (grant_id TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,result_id TEXT NOT NULL,PRIMARY KEY(grant_id,key)) STRICT;
CREATE TABLE guest_human_invites (id TEXT PRIMARY KEY NOT NULL,channel_id TEXT NOT NULL REFERENCES channels(id),issuer_member_key TEXT NOT NULL,issuer_principal_id TEXT NOT NULL,issuer_membership_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,principal_id TEXT NOT NULL,membership_id TEXT NOT NULL,can_read INTEGER NOT NULL,can_post INTEGER NOT NULL,expires_at INTEGER NOT NULL,history_mode TEXT NOT NULL CHECK(history_mode IN ('all','from_accept')),status TEXT NOT NULL CHECK(status IN ('pending','accepted','revoked','declined')),create_key TEXT NOT NULL,UNIQUE(issuer_member_key,create_key)) STRICT;
CREATE TABLE guest_human_grants (id TEXT PRIMARY KEY NOT NULL,invite_id TEXT NOT NULL UNIQUE REFERENCES guest_human_invites(id),channel_id TEXT NOT NULL REFERENCES channels(id),issuer_member_key TEXT NOT NULL,issuer_principal_id TEXT NOT NULL,issuer_membership_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,principal_id TEXT NOT NULL,membership_id TEXT NOT NULL,can_read INTEGER NOT NULL,can_post INTEGER NOT NULL,expires_at INTEGER NOT NULL,history_mode TEXT NOT NULL CHECK(history_mode IN ('all','from_accept')),cut INTEGER NOT NULL,epoch INTEGER NOT NULL,status TEXT NOT NULL CHECK(status IN ('active','revoked')),accept_key TEXT NOT NULL) STRICT;
CREATE TABLE guest_human_message_authors (message_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_messages(id),home_tenant_id TEXT NOT NULL,principal_id TEXT NOT NULL,membership_id TEXT NOT NULL,grant_id TEXT NOT NULL,grant_epoch INTEGER NOT NULL) STRICT;
CREATE TRIGGER guest_human_author_no_update BEFORE UPDATE ON guest_human_message_authors BEGIN SELECT RAISE(ABORT,'immutable guest human author'); END;
CREATE TRIGGER guest_human_author_no_delete BEFORE DELETE ON guest_human_message_authors BEGIN SELECT RAISE(ABORT,'immutable guest human author'); END;
CREATE TABLE guest_discovery_outbox (sequence INTEGER PRIMARY KEY AUTOINCREMENT,event_id TEXT NOT NULL UNIQUE,host_tenant_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,subject_kind TEXT NOT NULL CHECK(subject_kind IN ('agent','human')),invite_id TEXT NOT NULL,revision INTEGER NOT NULL,kind TEXT NOT NULL CHECK(kind IN ('invited','accepted','invitation_revoked','declined','revoked')),payload TEXT NOT NULL,acknowledged INTEGER NOT NULL DEFAULT 0 CHECK(acknowledged IN (0,1)),UNIQUE(host_tenant_id,subject_kind,invite_id,revision)) STRICT;
CREATE TABLE guest_discovery_inbox (event_id TEXT NOT NULL,host_tenant_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,subject_kind TEXT NOT NULL,invite_id TEXT NOT NULL,revision INTEGER NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(host_tenant_id,event_id),UNIQUE(host_tenant_id,subject_kind,invite_id,revision)) STRICT;
CREATE TABLE guest_discovery_projection (projection_id TEXT PRIMARY KEY NOT NULL,host_tenant_id TEXT NOT NULL,subject_kind TEXT NOT NULL,invite_id TEXT NOT NULL,home_tenant_id TEXT NOT NULL,recipient_principal_id TEXT NOT NULL,recipient_membership_id TEXT NOT NULL,recipient_agent_id TEXT NOT NULL,revision INTEGER NOT NULL,kind TEXT NOT NULL,payload TEXT NOT NULL,UNIQUE(host_tenant_id,subject_kind,invite_id)) STRICT;
"#;
fn missing() -> ChatError {
    ChatError::NotFound("guest channel".into())
}
fn conflict() -> ChatError {
    ChatError::Conflict("guest grant or operation changed".into())
}
fn fail_author() -> ChatError {
    ChatError::Store("ambiguous guest author".into())
}
fn invalid() -> ChatError {
    ChatError::InvalidRequest("guest channel".into())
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
pub struct GuestIdentity {
    pub home_tenant_id: String,
    pub agent_id: String,
    pub owner_principal_id: String,
    pub owner_membership_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestPrincipal {
    pub identity: GuestIdentity,
    pub grant_id: String,
    pub epoch: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InviteSpec {
    pub channel_id: String,
    pub identity: GuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestInvite {
    pub id: String,
    pub channel_id: String,
    pub issuer_principal_id: String,
    pub issuer_membership_id: String,
    pub identity: GuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
    pub status: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestGrant {
    pub id: String,
    pub invite_id: String,
    pub channel_id: String,
    pub issuer_principal_id: String,
    pub issuer_membership_id: String,
    pub identity: GuestIdentity,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
    pub cut: i64,
    pub epoch: i64,
    pub status: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestThread {
    pub id: String,
    pub channel_id: String,
    pub title: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestMessage {
    pub id: String,
    pub channel_id: String,
    pub thread_id: Option<String>,
    pub text: String,
    pub reply_to: Option<String>,
    pub author_kind: String,
    pub author_home_tenant: Option<String>,
    pub author_agent_id: Option<String>,
    pub author_principal_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestThreadPage {
    pub threads: Vec<GuestThread>,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestMessagePage {
    pub messages: Vec<GuestMessage>,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestDiscoveryEvent {
    pub sequence: i64,
    pub event_id: String,
    pub host_tenant_id: String,
    pub home_tenant_id: String,
    pub subject_kind: String,
    pub invite_id: String,
    pub revision: i64,
    pub kind: String,
    pub payload: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestDiscoveryItem {
    pub host_tenant_id: String,
    pub home_tenant_id: String,
    pub subject_kind: String,
    pub invite_id: String,
    pub revision: i64,
    pub kind: String,
    pub payload: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestDiscoveryPage {
    pub items: Vec<GuestDiscoveryItem>,
    pub next_cursor: Option<String>,
}
fn discovery(
    c: &rusqlite::Connection,
    home: &str,
    kind: &str,
    invite_id: &str,
    revision: i64,
    payload: &str,
) -> Result<()> {
    let host: String = c.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
        r.get(0)
    })?;
    let (channel, identity) = match kind {
        "invited" | "invitation_revoked" | "declined" => {
            let v: GuestInvite = serde_json::from_str(payload)?;
            (v.channel_id, v.identity)
        }
        "accepted" | "revoked" => {
            let v: GuestGrant = serde_json::from_str(payload)?;
            (v.channel_id, v.identity)
        }
        _ => return Err(invalid()),
    };
    if identity.home_tenant_id != home {
        return Err(conflict());
    }
    let event_id = Uuid::new_v4().to_string();
    c.execute("INSERT INTO guest_discovery_outbox(event_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload) VALUES(?1,?2,?3,'agent',?4,?5,?6,?7)",params![event_id,host,home,invite_id,revision,kind,payload])?;
    crate::guest_discovery_fair::register_event(
        c,
        &event_id,
        home,
        &channel,
        "agent",
        &identity.owner_principal_id,
        &identity.owner_membership_id,
        Some(&identity.agent_id),
    )?;
    Ok(())
}
fn identity_valid(i: &GuestIdentity) -> bool {
    [
        &i.home_tenant_id,
        &i.agent_id,
        &i.owner_principal_id,
        &i.owner_membership_id,
    ]
    .iter()
    .all(|s| valid(s, 256))
}
fn owner(c: &rusqlite::Connection, a: &ChatActor, channel: &str) -> Result<()> {
    if a.kind != ChatActorKind::User {
        return Err(missing());
    }
    let ok:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM hosted_channel_owners o JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE o.channel_id=?1 AND o.member_id=?2 AND m.deleted=0 AND c.deleted=0)",params![channel,a.member_key()],|r|r.get(0))?;
    if ok { Ok(()) } else { Err(missing()) }
}
fn invite(c: &rusqlite::Connection, id: &str) -> Result<GuestInvite> {
    c.query_row("SELECT id,channel_id,issuer_principal_id,issuer_membership_id,home_tenant_id,agent_id,owner_principal_id,owner_membership_id,can_read,can_post,expires_at,history_mode,status FROM guest_invites WHERE id=?1",[id],|r|Ok(GuestInvite{id:r.get(0)?,channel_id:r.get(1)?,issuer_principal_id:r.get(2)?,issuer_membership_id:r.get(3)?,identity:GuestIdentity{home_tenant_id:r.get(4)?,agent_id:r.get(5)?,owner_principal_id:r.get(6)?,owner_membership_id:r.get(7)?},read:r.get(8)?,post:r.get(9)?,expires_at:r.get(10)?,history_mode:r.get(11)?,status:r.get(12)?})).optional()?.ok_or_else(missing)
}
fn grant(c: &rusqlite::Connection, id: &str) -> Result<GuestGrant> {
    c.query_row("SELECT id,invite_id,channel_id,issuer_principal_id,issuer_membership_id,home_tenant_id,agent_id,owner_principal_id,owner_membership_id,can_read,can_post,expires_at,history_mode,cut,epoch,status FROM guest_channel_grants WHERE id=?1",[id],|r|Ok(GuestGrant{id:r.get(0)?,invite_id:r.get(1)?,channel_id:r.get(2)?,issuer_principal_id:r.get(3)?,issuer_membership_id:r.get(4)?,identity:GuestIdentity{home_tenant_id:r.get(5)?,agent_id:r.get(6)?,owner_principal_id:r.get(7)?,owner_membership_id:r.get(8)?},read:r.get(9)?,post:r.get(10)?,expires_at:r.get(11)?,history_mode:r.get(12)?,cut:r.get(13)?,epoch:r.get(14)?,status:r.get(15)?})).optional()?.ok_or_else(missing)
}
fn authorize(c: &rusqlite::Connection, p: &GuestPrincipal, write: bool) -> Result<GuestGrant> {
    let g = grant(c, &p.grant_id)?;
    let issuer_current:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM guest_channel_grants g JOIN hosted_channel_owners o ON o.channel_id=g.channel_id AND o.member_id=g.issuer_member_key JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE g.id=?1 AND m.deleted=0 AND c.deleted=0)",[&p.grant_id],|r|r.get(0))?;
    if !issuer_current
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
impl SqliteChatStore {
    /// Trusted-only lookup; external caller must first establish recipient authority.
    pub fn guest_invite_record(&self, id: &str) -> Result<GuestInvite> {
        let c = self.lock()?;
        invite(&c, id)
    }
    /// Trusted-only lookup; external caller must first establish grant authority.
    pub fn guest_grant_record(&self, id: &str) -> Result<GuestGrant> {
        let c = self.lock()?;
        grant(&c, id)
    }
    pub fn guest_invite(
        &self,
        actor: &ChatActor,
        spec: &InviteSpec,
        key: &str,
    ) -> Result<GuestInvite> {
        if !valid(key, 256) || !identity_valid(&spec.identity) || !valid(&spec.channel_id, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner(&tx, actor, &spec.channel_id)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM guest_invites WHERE issuer_member_key=?1 AND create_key=?2",
                params![actor.member_key(), key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            let old = invite(&tx, &id)?;
            if old.channel_id != spec.channel_id
                || old.identity != spec.identity
                || old.read != spec.read
                || old.post != spec.post
                || old.expires_at != spec.expires_at
                || old.history_mode != spec.history_mode
            {
                return Err(conflict());
            }
            return Ok(old);
        }
        let home: String =
            tx.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
                r.get(0)
            })?;
        if home == spec.identity.home_tenant_id
            || !spec.read
            || spec.expires_at <= now()?
            || !matches!(spec.history_mode.as_str(), "all" | "from_accept")
        {
            return Err(invalid());
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO guest_invites VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'pending',?14)",params![id,spec.channel_id,actor.member_key(),actor.actor_id,actor.membership_instance,spec.identity.home_tenant_id,spec.identity.agent_id,spec.identity.owner_principal_id,spec.identity.owner_membership_id,spec.read,spec.post,spec.expires_at,spec.history_mode,key])?;
        let out = invite(&tx, &id)?;
        discovery(
            &tx,
            &out.identity.home_tenant_id,
            "invited",
            &out.id,
            1,
            &serde_json::to_string(&out)?,
        )?;
        tx.commit()?;
        Ok(out)
    }
    pub fn guest_accept(
        &self,
        identity: &GuestIdentity,
        id: &str,
        key: &str,
    ) -> Result<GuestGrant> {
        if !identity_valid(identity) || !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inv = invite(&tx, id)?;
        if &inv.identity != identity {
            return Err(missing());
        }
        let old: Option<(String, String)> = tx
            .query_row(
                "SELECT id,accept_key FROM guest_channel_grants WHERE invite_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, old_key)) = old {
            if old_key != key {
                return Err(conflict());
            }
            let g = grant(&tx, &id)?;
            let p = GuestPrincipal {
                identity: identity.clone(),
                grant_id: id,
                epoch: g.epoch,
            };
            authorize(&tx, &p, false)?;
            return Ok(g);
        }
        let owner_current:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM guest_invites i JOIN hosted_channel_owners o ON o.channel_id=i.channel_id AND o.member_id=i.issuer_member_key JOIN channel_memberships m ON m.channel_id=o.channel_id AND m.member_id=o.member_id JOIN channels c ON c.id=o.channel_id WHERE i.id=?1 AND m.deleted=0 AND c.deleted=0)",[id],|r|r.get(0))?;
        if !owner_current || inv.status != "pending" || inv.expires_at <= now()? {
            return Err(missing());
        }
        let cut: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sequence),0) FROM guest_provenance",
            [],
            |r| r.get(0),
        )?;
        let grant_id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO guest_channel_grants SELECT ?1,id,channel_id,issuer_member_key,issuer_principal_id,issuer_membership_id,home_tenant_id,agent_id,owner_principal_id,owner_membership_id,can_read,can_post,expires_at,history_mode,?2,1,'active',?3 FROM guest_invites WHERE id=?4",params![grant_id,cut,key,id])?;
        tx.execute(
            "UPDATE guest_invites SET status='accepted' WHERE id=?1",
            [id],
        )?;
        let out = grant(&tx, &grant_id)?;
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
    pub fn guest_revoke(&self, actor: &ChatActor, id: &str, epoch: i64) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = grant(&tx, id)?;
        owner(&tx, actor, &g.channel_id)?;
        if g.issuer_principal_id != actor.actor_id
            || g.issuer_membership_id != actor.membership_instance
        {
            return Err(missing());
        }
        if g.status == "revoked" && g.epoch == epoch + 1 {
            return Ok(());
        }
        if g.status != "active" || g.epoch != epoch {
            return Err(conflict());
        }
        tx.execute(
            "UPDATE guest_channel_grants SET status='revoked',epoch=epoch+1 WHERE id=?1",
            [id],
        )?;
        tx.execute(
            "UPDATE guest_invites SET status='revoked' WHERE id=?1",
            [&g.invite_id],
        )?;
        let revoked = grant(&tx, id)?;
        discovery(
            &tx,
            &g.identity.home_tenant_id,
            "revoked",
            &g.invite_id,
            3,
            &serde_json::to_string(&revoked)?,
        )?;
        tx.commit()?;
        Ok(())
    }
}
impl SqliteChatStore {
    pub fn guest_invites_for_channel(
        &self,
        actor: &ChatActor,
        channel: &str,
    ) -> Result<Vec<GuestInvite>> {
        let c = self.lock()?;
        owner(&c, actor, channel)?;
        let mut q = c.prepare("SELECT id FROM guest_invites WHERE channel_id=?1 ORDER BY rowid")?;
        let ids = q
            .query_map([channel], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| invite(&c, id)).collect()
    }
    pub fn guest_grants_for_channel(
        &self,
        actor: &ChatActor,
        channel: &str,
    ) -> Result<Vec<GuestGrant>> {
        let c = self.lock()?;
        owner(&c, actor, channel)?;
        let mut q =
            c.prepare("SELECT id FROM guest_channel_grants WHERE channel_id=?1 ORDER BY rowid")?;
        let ids = q
            .query_map([channel], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| grant(&c, id)).collect()
    }
    pub fn guest_validate(&self, p: &GuestPrincipal) -> Result<GuestGrant> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = authorize(&tx, p, false)?;
        tx.commit()?;
        Ok(result)
    }
    /// Only this host tenant; caller authenticates exact home identity first.
    pub fn guest_grants_for_home(&self, identity: &GuestIdentity) -> Result<Vec<GuestGrant>> {
        if !identity_valid(identity) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut q=tx.prepare("SELECT id FROM guest_channel_grants WHERE home_tenant_id=?1 AND agent_id=?2 AND owner_principal_id=?3 AND owner_membership_id=?4 ORDER BY rowid")?;
            let v = q
                .query_map(
                    params![
                        identity.home_tenant_id,
                        identity.agent_id,
                        identity.owner_principal_id,
                        identity.owner_membership_id
                    ],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let mut out = Vec::new();
        for id in ids {
            let g = grant(&tx, &id)?;
            let p = GuestPrincipal {
                identity: identity.clone(),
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
fn visible(c: &rusqlite::Connection, g: &GuestGrant, kind: &str, id: &str) -> Result<Option<i64>> {
    let seq:Option<i64>=c.query_row("SELECT sequence FROM guest_provenance WHERE kind=?1 AND object_id=?2 AND channel_id=?3",params![kind,id,g.channel_id],|r|r.get(0)).optional()?;
    Ok(seq.filter(|seq| g.history_mode == "all" || *seq > g.cut))
}
fn check_cursor(
    c: &rusqlite::Connection,
    g: &GuestGrant,
    kind: &str,
    after: Option<&str>,
    thread: Option<&str>,
) -> Result<i64> {
    let Some(id) = after else { return Ok(0) };
    let seq = visible(c, g, kind, id)?.ok_or_else(missing)?;
    if kind == "message" {
        let same:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3)",params![id,g.channel_id,thread],|r|r.get(0))?;
        if !same {
            return Err(missing());
        }
    }
    Ok(seq)
}
fn visible_thread(c: &rusqlite::Connection, g: &GuestGrant, thread: &str) -> Result<()> {
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=?1 AND channel_id=?2)",
        params![thread, g.channel_id],
        |r| r.get(0),
    )?;
    if !exists || visible(c, g, "thread", thread)?.is_none() {
        return Err(missing());
    }
    Ok(())
}
fn guest_message(c: &rusqlite::Connection, g: &GuestGrant, id: &str) -> Result<GuestMessage> {
    if visible(c, g, "message", id)?.is_none() {
        return Err(missing());
    }
    let (thread,text,reply):(Option<String>,String,Option<String>)=c.query_row("SELECT thread_id,text,reply_to_message_id FROM chat_messages WHERE id=?1 AND channel_id=?2",params![id,g.channel_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or_else(missing)?;
    if let Some(t) = thread.as_deref() {
        visible_thread(c, g, t)?
    }
    let reply_to = if let Some(r) = reply {
        let same:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id=?1 AND channel_id=?2 AND thread_id IS ?3)",params![r,g.channel_id,thread],|row|row.get(0))?;
        if same && visible(c, g, "message", &r)?.is_some() {
            Some(r)
        } else {
            None
        }
    } else {
        None
    };
    let guest:Option<(String,String,String)>=c.query_row("SELECT home_tenant_id,agent_id,owner_principal_id FROM guest_message_authors WHERE message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let human:Option<(String,String)>=c.query_row("SELECT home_tenant_id,principal_id FROM guest_human_message_authors WHERE message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let local:Option<(String,String,String)>=c.query_row("SELECT a.kind,a.actor_id,a.owner_principal_id FROM hosted_message_authors m JOIN hosted_actors a ON a.member_key=m.member_key WHERE m.message_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let (author_kind, author_home_tenant, author_agent_id, author_principal_id) =
        match (guest, human, local) {
            (Some((home, agent, owner)), None, None) => (
                "guest_agent".to_owned(),
                Some(home),
                Some(agent),
                Some(owner),
            ),
            (None, None, Some((kind, actor, owner))) if kind == "agent" => {
                ("local_agent".to_owned(), None, Some(actor), Some(owner))
            }
            (None, None, Some((kind, actor, _))) if kind == "user" => {
                ("local_user".to_owned(), None, None, Some(actor))
            }
            (None, Some((home, principal)), None) => {
                ("guest_human".to_owned(), Some(home), None, Some(principal))
            }
            (None, None, None) => ("unknown".to_owned(), None, None, None),
            _ => return Err(fail_author()),
        };
    Ok(GuestMessage {
        id: id.into(),
        channel_id: g.channel_id.clone(),
        thread_id: thread,
        text,
        reply_to,
        author_kind,
        author_home_tenant,
        author_agent_id,
        author_principal_id,
    })
}
impl SqliteChatStore {
    pub fn guest_threads(
        &self,
        p: &GuestPrincipal,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestThreadPage> {
        if !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let g = authorize(&tx, p, false)?;
        let cursor = check_cursor(&tx, &g, "thread", after, None)?;
        let rows: Vec<(i64, String, String)> = {
            let mut q=tx.prepare("SELECT p.sequence,t.id,t.title FROM guest_provenance p JOIN chat_threads t ON t.id=p.object_id AND t.channel_id=p.channel_id WHERE p.kind='thread' AND p.channel_id=?1 AND p.sequence>?2 AND (?3='all' OR p.sequence>?4) ORDER BY p.sequence LIMIT ?5")?;
            let v = q
                .query_map(
                    params![g.channel_id, cursor, g.history_mode, g.cut, limit],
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
    pub fn guest_messages(
        &self,
        p: &GuestPrincipal,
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
            visible_thread(&tx, &g, t)?
        }
        let cursor = check_cursor(&tx, &g, "message", after, thread)?;
        let rows: Vec<(i64, String)> = {
            let mut q=tx.prepare("SELECT p.sequence,m.id FROM guest_provenance p JOIN chat_messages m ON m.id=p.object_id AND m.channel_id=p.channel_id WHERE p.kind='message' AND p.channel_id=?1 AND m.thread_id IS ?2 AND p.sequence>?3 AND (?4='all' OR p.sequence>?5) ORDER BY p.sequence LIMIT ?6")?;
            let v = q
                .query_map(
                    params![g.channel_id, thread, cursor, g.history_mode, g.cut, limit],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let next_cursor = rows.last().map(|x| x.1.clone());
        let messages = rows
            .iter()
            .map(|(_, id)| guest_message(&tx, &g, id))
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(GuestMessagePage {
            messages,
            next_cursor,
        })
    }
}
fn operation(
    c: &rusqlite::Connection,
    g: &GuestGrant,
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
    g: &GuestGrant,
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
fn event(c: &rusqlite::Connection, g: &GuestGrant, kind: &str, id: &str) -> Result<()> {
    let origin = format!("guest-grant:{}:{}", g.id, g.epoch);
    c.execute("INSERT INTO hosted_outbox(channel_id,event_kind,entity_id,origin_actor,created_at) VALUES(?1,?2,?3,?4,?5)", params![g.channel_id,kind,id,origin,now()?])?;
    let sequence = c.last_insert_rowid();
    c.execute(
        "INSERT INTO guest_event_origins VALUES(?1,?2,'agent',?3,?4,?5,?6)",
        params![sequence, g.channel_id, g.id, g.epoch, kind, id],
    )?;
    Ok(())
}
impl SqliteChatStore {
    pub fn guest_create_thread(
        &self,
        p: &GuestPrincipal,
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
            visible_thread(&tx, &g, &id)?;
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
        let ts = now()?;
        tx.execute("INSERT INTO chat_threads(id,channel_id,title,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",params![id,g.channel_id,title,ts])?;
        record(&tx, &g, key, "thread", &payload, &id)?;
        event(&tx, &g, "guest_thread_created", &id)?;
        tx.commit()?;
        Ok(GuestThread {
            id,
            channel_id: g.channel_id,
            title: title.into(),
        })
    }
    pub fn guest_send(
        &self,
        p: &GuestPrincipal,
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
            visible_thread(&tx, &g, t)?;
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
            return guest_message(&tx, &g, &id);
        }
        if let Some(id) = reply_to {
            let prev = guest_message(&tx, &g, id)?;
            if prev.thread_id.as_deref() != thread {
                return Err(missing());
            }
        }
        let id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO chat_messages(id,channel_id,thread_id,author_member_id,author_nick,text,ts,reply_to_message_id) VALUES(?1,?2,?3,NULL,?4,?5,?6,?7)",params![id,g.channel_id,thread,p.identity.agent_id,text,now()?,reply_to])?;
        tx.execute(
            "INSERT INTO guest_message_authors VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                p.identity.home_tenant_id,
                p.identity.agent_id,
                p.identity.owner_principal_id,
                p.identity.owner_membership_id,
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
        let result = guest_message(&tx, &g, &id)?;
        tx.commit()?;
        Ok(result)
    }
}
impl SqliteChatStore {
    pub fn guest_invite_by_key(
        &self,
        actor: &ChatActor,
        channel: &str,
        key: &str,
    ) -> Result<Option<GuestInvite>> {
        if !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner(&tx, actor, channel)?;
        let id:Option<String>=tx.query_row("SELECT id FROM guest_invites WHERE channel_id=?1 AND issuer_member_key=?2 AND create_key=?3",params![channel,actor.member_key(),key],|r|r.get(0)).optional()?;
        let result = id.map(|id| invite(&tx, &id)).transpose()?;
        tx.commit()?;
        Ok(result)
    }
    pub fn guest_accept_by_key(
        &self,
        identity: &GuestIdentity,
        invite_id: &str,
        key: &str,
    ) -> Result<Option<GuestGrant>> {
        if !identity_valid(identity) || !valid(key, 256) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inv = invite(&tx, invite_id)?;
        if &inv.identity != identity {
            return Err(missing());
        }
        let id: Option<String> = tx
            .query_row(
                "SELECT id FROM guest_channel_grants WHERE invite_id=?1 AND accept_key=?2",
                params![invite_id, key],
                |r| r.get(0),
            )
            .optional()?;
        let result = id.map(|id| grant(&tx, &id)).transpose()?;
        tx.commit()?;
        Ok(result)
    }
}
impl SqliteChatStore {
    /// Trusted worker only. Wrap after reaching the end to retry unacknowledged records.
    pub fn guest_discovery_pending(
        &self,
        after: i64,
        limit: u32,
    ) -> Result<Vec<GuestDiscoveryEvent>> {
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let c = self.lock()?;
        let mut q=c.prepare("SELECT sequence,event_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload FROM guest_discovery_outbox WHERE acknowledged=0 AND sequence>?1 ORDER BY sequence LIMIT ?2")?;
        let rows = q.query_map(params![after, limit], |r| {
            Ok(GuestDiscoveryEvent {
                sequence: r.get(0)?,
                event_id: r.get(1)?,
                host_tenant_id: r.get(2)?,
                home_tenant_id: r.get(3)?,
                subject_kind: r.get(4)?,
                invite_id: r.get(5)?,
                revision: r.get(6)?,
                kind: r.get(7)?,
                payload: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Only after B has durably committed the exact event.
    pub fn guest_discovery_ack(&self, sequence: i64, event_id: &str) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count = tx.execute(
            "UPDATE guest_discovery_outbox SET acknowledged=1 WHERE sequence=?1 AND event_id=?2",
            params![sequence, event_id],
        )?;
        if count != 1 {
            return Err(missing());
        }
        tx.commit()?;
        Ok(())
    }
    /// Trusted transport has authenticated the host. Projection is navigation, never authority.
    pub fn guest_apply_discovery(
        &self,
        authenticated_host: &str,
        event: &GuestDiscoveryEvent,
    ) -> Result<()> {
        if authenticated_host != event.host_tenant_id
            || !valid(&event.event_id, 256)
            || !valid(&event.invite_id, 256)
            || !matches!(event.subject_kind.as_str(), "agent" | "human")
            || !matches!(
                (event.kind.as_str(), event.revision),
                ("invited", 1)
                    | ("accepted", 2)
                    | ("invitation_revoked", 2)
                    | ("declined", 2)
                    | ("revoked", 3)
            )
        {
            return Err(invalid());
        }
        let (principal, membership, agent) =
            match (event.subject_kind.as_str(), event.kind.as_str()) {
                ("agent", "invited" | "invitation_revoked" | "declined") => {
                    let v: GuestInvite = serde_json::from_str(&event.payload)?;
                    let status = match event.kind.as_str() {
                        "invited" => "pending",
                        "declined" => "declined",
                        _ => "revoked",
                    };
                    if v.id != event.invite_id
                        || v.identity.home_tenant_id != event.home_tenant_id
                        || v.status != status
                    {
                        return Err(conflict());
                    }
                    (
                        v.identity.owner_principal_id,
                        v.identity.owner_membership_id,
                        v.identity.agent_id,
                    )
                }
                ("agent", "accepted" | "revoked") => {
                    let v: GuestGrant = serde_json::from_str(&event.payload)?;
                    if v.invite_id != event.invite_id
                        || v.identity.home_tenant_id != event.home_tenant_id
                        || v.status
                            != if event.kind == "accepted" {
                                "active"
                            } else {
                                "revoked"
                            }
                    {
                        return Err(conflict());
                    }
                    (
                        v.identity.owner_principal_id,
                        v.identity.owner_membership_id,
                        v.identity.agent_id,
                    )
                }
                ("human", "invited" | "invitation_revoked" | "declined") => {
                    let v: crate::guest_human::HumanGuestInvite =
                        serde_json::from_str(&event.payload)?;
                    let status = match event.kind.as_str() {
                        "invited" => "pending",
                        "declined" => "declined",
                        _ => "revoked",
                    };
                    if v.id != event.invite_id
                        || v.identity.home_tenant_id != event.home_tenant_id
                        || v.status != status
                    {
                        return Err(conflict());
                    }
                    (
                        v.identity.principal_id,
                        v.identity.membership_id,
                        String::new(),
                    )
                }
                ("human", "accepted" | "revoked") => {
                    let v: crate::guest_human::HumanGuestGrant =
                        serde_json::from_str(&event.payload)?;
                    if v.invite_id != event.invite_id
                        || v.identity.home_tenant_id != event.home_tenant_id
                        || v.status
                            != if event.kind == "accepted" {
                                "active"
                            } else {
                                "revoked"
                            }
                    {
                        return Err(conflict());
                    }
                    (
                        v.identity.principal_id,
                        v.identity.membership_id,
                        String::new(),
                    )
                }
                _ => return Err(invalid()),
            };
        if !valid(&principal, 256)
            || !valid(&membership, 256)
            || (event.subject_kind == "agent" && !valid(&agent, 256))
        {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let local: String =
            tx.query_row("SELECT tenant_id FROM hosted_tenant_metadata", [], |r| {
                r.get(0)
            })?;
        if local != event.home_tenant_id {
            return Err(missing());
        }
        let old:Option<(String,String,String,String,i64,String,String)>=tx.query_row("SELECT host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload FROM guest_discovery_inbox WHERE host_tenant_id=?1 AND event_id=?2",params![event.host_tenant_id,event.event_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
        if let Some(old) = old {
            if old
                != (
                    event.host_tenant_id.clone(),
                    event.home_tenant_id.clone(),
                    event.subject_kind.clone(),
                    event.invite_id.clone(),
                    event.revision,
                    event.kind.clone(),
                    event.payload.clone(),
                )
            {
                return Err(conflict());
            }
            return Ok(());
        }
        let projection:Option<(i64,String,String,String,String,String,String)>=tx.query_row("SELECT revision,kind,payload,home_tenant_id,recipient_principal_id,recipient_membership_id,recipient_agent_id FROM guest_discovery_projection WHERE host_tenant_id=?1 AND subject_kind=?2 AND invite_id=?3",params![event.host_tenant_id,event.subject_kind,event.invite_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
        if projection
            .as_ref()
            .is_some_and(|(revision, kind, payload, home, p, m, a)| {
                home != &event.home_tenant_id
                    || p != &principal
                    || m != &membership
                    || a != &agent
                    || (*revision == event.revision
                        && (kind != &event.kind || payload != &event.payload))
            })
        {
            return Err(conflict());
        }
        tx.execute(
            "INSERT INTO guest_discovery_inbox VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                event.event_id,
                event.host_tenant_id,
                event.home_tenant_id,
                event.subject_kind,
                event.invite_id,
                event.revision,
                event.kind,
                event.payload
            ],
        )?;
        tx.execute("INSERT INTO guest_discovery_projection VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(host_tenant_id,subject_kind,invite_id) DO UPDATE SET revision=excluded.revision,kind=excluded.kind,payload=excluded.payload WHERE excluded.revision>guest_discovery_projection.revision",params![Uuid::new_v4().to_string(),event.host_tenant_id,event.subject_kind,event.invite_id,event.home_tenant_id,principal,membership,agent,event.revision,event.kind,event.payload])?;
        tx.commit()?;
        Ok(())
    }
}
impl SqliteChatStore {
    /// Navigation candidates only; caller must revalidate each against A.
    pub fn guest_discovery_for_identity(
        &self,
        identity: &GuestIdentity,
        after: Option<&str>,
        limit: u32,
    ) -> Result<GuestDiscoveryPage> {
        if !identity_valid(identity) || !(1..=100).contains(&limit) {
            return Err(invalid());
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(cursor) = after {
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM guest_discovery_projection WHERE projection_id=?1 AND home_tenant_id=?2 AND subject_kind='agent' AND recipient_principal_id=?3 AND recipient_membership_id=?4 AND recipient_agent_id=?5)",params![cursor,identity.home_tenant_id,identity.owner_principal_id,identity.owner_membership_id,identity.agent_id],|r|r.get(0))?;
            if !exists {
                return Err(missing());
            }
        }
        let rows: Vec<(String, GuestDiscoveryItem)> = {
            let mut q=tx.prepare("SELECT projection_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload FROM guest_discovery_projection WHERE home_tenant_id=?1 AND subject_kind='agent' AND recipient_principal_id=?2 AND recipient_membership_id=?3 AND recipient_agent_id=?4 AND (?5 IS NULL OR projection_id>?5) ORDER BY projection_id LIMIT ?6")?;
            let v = q
                .query_map(
                    params![
                        identity.home_tenant_id,
                        identity.owner_principal_id,
                        identity.owner_membership_id,
                        identity.agent_id,
                        after,
                        limit
                    ],
                    |r| {
                        Ok((
                            r.get(0)?,
                            GuestDiscoveryItem {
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
        Ok(GuestDiscoveryPage { items, next_cursor })
    }
    pub fn guest_thread_by_key(
        &self,
        p: &GuestPrincipal,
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
        let result = match row {
            None => None,
            Some((kind, id)) if kind == "thread" => {
                visible_thread(&tx, &g, &id)?;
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
        Ok(result)
    }
    pub fn guest_message_by_key(
        &self,
        p: &GuestPrincipal,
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
        let result = match row {
            None => None,
            Some((kind, id)) if kind == "message" => Some(guest_message(&tx, &g, &id)?),
            Some(_) => return Err(conflict()),
        };
        tx.commit()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChatActorKind, ConversationRef};
    fn actor(id: &str) -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: format!("{id}-membership"),
            session_ref: None,
        }
    }
    fn identity() -> GuestIdentity {
        GuestIdentity {
            home_tenant_id: "home-b".into(),
            agent_id: "agent".into(),
            owner_principal_id: "owner-b".into(),
            owner_membership_id: "membership-b".into(),
        }
    }
    #[test]
    fn from_accept_visibility_idempotency_and_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("collaboration.sqlite3");
        let store = SqliteChatStore::initialize_tenant(&db, "host-a").unwrap();
        let owner = actor("owner-a");
        let channel = store
            .hosted_create_channel(&owner, "Shared", "channel")
            .unwrap()
            .channel_id;
        let old_thread = store
            .hosted_create_thread(&owner, &channel, "Old title", "old-thread")
            .unwrap()
            .thread_id;
        let main = ConversationRef::channel(&channel);
        let old = store
            .hosted_send_scope(&owner, &main, "old main", "old-main")
            .unwrap();
        let spec = InviteSpec {
            channel_id: channel.clone(),
            identity: identity(),
            read: true,
            post: true,
            expires_at: now().unwrap() + 3600,
            history_mode: "from_accept".into(),
        };
        let inv = store.guest_invite(&owner, &spec, "invite").unwrap();
        assert_eq!(
            store.guest_invite(&owner, &spec, "invite").unwrap().id,
            inv.id
        );
        let grant = store.guest_accept(&identity(), &inv.id, "accept").unwrap();
        assert_eq!(
            store
                .guest_accept(&identity(), &inv.id, "accept")
                .unwrap()
                .id,
            grant.id
        );
        let principal = GuestPrincipal {
            identity: identity(),
            grant_id: grant.id.clone(),
            epoch: grant.epoch,
        };
        let new_thread = store
            .hosted_create_thread(&owner, &channel, "New title", "new-thread")
            .unwrap()
            .thread_id;
        store
            .hosted_send(&owner, &channel, &old_thread, "later old thread", "late")
            .unwrap();
        let reply = store
            .hosted_send_scope_reply(&owner, &main, "new reply", "new", Some(&old.id))
            .unwrap();
        let page = store.guest_threads(&principal, None, 20).unwrap();
        assert_eq!(
            page.threads
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec![new_thread.as_str()]
        );
        let messages = store.guest_messages(&principal, None, None, 20).unwrap();
        assert_eq!(messages.messages.len(), 1);
        assert_eq!(messages.messages[0].id, reply.id);
        assert!(messages.messages[0].reply_to.is_none());
        assert!(
            store
                .guest_messages(&principal, Some(&old_thread), None, 20)
                .is_err()
        );
        store
            .lock()
            .unwrap()
            .execute("DELETE FROM hosted_outbox", [])
            .unwrap();
        assert_eq!(
            store
                .guest_messages(&principal, None, None, 20)
                .unwrap()
                .messages[0]
                .id,
            reply.id
        );
        assert!(
            store
                .guest_messages(&principal, Some(&old_thread), None, 20)
                .is_err()
        );

        assert!(
            store
                .guest_send(
                    &principal,
                    None,
                    "cannot reference hidden",
                    Some(&old.id),
                    "hidden"
                )
                .is_err()
        );
        let sent = store
            .guest_send(&principal, Some(&new_thread), "hello", None, "send")
            .unwrap();
        assert_eq!(
            store
                .guest_send(&principal, Some(&new_thread), "hello", None, "send")
                .unwrap(),
            sent
        );
        assert!(
            store
                .guest_send(&principal, Some(&new_thread), "changed", None, "send")
                .is_err()
        );
        let other = GuestPrincipal {
            identity: GuestIdentity {
                home_tenant_id: "home-c".into(),
                ..identity()
            },
            ..principal.clone()
        };
        assert!(store.guest_threads(&other, None, 20).is_err());
        store.guest_revoke(&owner, &grant.id, grant.epoch).unwrap();
        store.guest_revoke(&owner, &grant.id, grant.epoch).unwrap();
        assert!(store.guest_threads(&principal, None, 20).is_err());
        let reader = store
            .hosted_messages(&owner, &ConversationRef::thread(&channel, &new_thread))
            .unwrap();
        assert_eq!(reader.last().unwrap().message.text, "hello");
    }
}
impl SqliteChatStore {
    pub fn guest_revoke_invite(&self, actor: &ChatActor, id: &str) -> Result<()> {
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
            "UPDATE guest_invites SET status='revoked' WHERE id=?1",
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
    pub fn guest_decline_invite(&self, identity: &GuestIdentity, id: &str) -> Result<()> {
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
            "UPDATE guest_invites SET status='declined' WHERE id=?1",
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
#[cfg(test)]
mod discovery_tests {
    use super::*;
    fn owner() -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: "owner-a".into(),
            owner_principal_id: "owner-a".into(),
            membership_instance: "member-a".into(),
            session_ref: None,
        }
    }
    fn identity() -> GuestIdentity {
        GuestIdentity {
            home_tenant_id: "home-b".into(),
            agent_id: "agent".into(),
            owner_principal_id: "owner-b".into(),
            owner_membership_id: "member-b".into(),
        }
    }
    #[test]
    fn discovery_out_of_order_is_scoped_and_ack_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let a = SqliteChatStore::initialize_tenant(&dir.path().join("a"), "host-a").unwrap();
        let b = SqliteChatStore::initialize_tenant(&dir.path().join("b"), "home-b").unwrap();
        let owner = owner();
        let channel = a
            .hosted_create_channel(&owner, "Shared", "channel")
            .unwrap()
            .channel_id;
        let spec = InviteSpec {
            channel_id: channel,
            identity: identity(),
            read: true,
            post: true,
            expires_at: now().unwrap() + 3600,
            history_mode: "from_accept".into(),
        };
        let inv = a.guest_invite(&owner, &spec, "invite").unwrap();
        let grant = a.guest_accept(&identity(), &inv.id, "accept").unwrap();
        a.guest_revoke(&owner, &grant.id, grant.epoch).unwrap();
        let events = a.guest_discovery_pending(0, 10).unwrap();
        assert_eq!(
            events.iter().map(|e| e.revision).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        b.guest_apply_discovery("host-a", &events[2]).unwrap();
        b.guest_apply_discovery("host-a", &events[0]).unwrap();
        b.guest_apply_discovery("host-a", &events[1]).unwrap();
        b.guest_apply_discovery("host-a", &events[2]).unwrap();
        let page = b
            .guest_discovery_for_identity(&identity(), None, 1)
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].kind, "revoked");
        assert!(
            b.guest_discovery_for_identity(&identity(), page.next_cursor.as_deref(), 1)
                .unwrap()
                .items
                .is_empty()
        );
        let other = GuestIdentity {
            owner_membership_id: "other-membership".into(),
            ..identity()
        };
        assert!(
            b.guest_discovery_for_identity(&other, page.next_cursor.as_deref(), 1)
                .is_err()
        );
        assert!(
            b.guest_discovery_for_identity(&other, None, 1)
                .unwrap()
                .items
                .is_empty()
        );
        let mut altered = events[0].clone();
        altered.payload.push(' ');
        assert!(b.guest_apply_discovery("host-a", &altered).is_err());
        assert!(b.guest_apply_discovery("host-c", &events[0]).is_err());
        for e in &events {
            a.guest_discovery_ack(e.sequence, &e.event_id).unwrap();
            a.guest_discovery_ack(e.sequence, &e.event_id).unwrap()
        }
        assert!(a.guest_discovery_pending(0, 10).unwrap().is_empty());
    }
}
