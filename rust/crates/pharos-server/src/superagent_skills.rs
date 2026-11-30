//! Durable, channel-scoped Super Agent skill versions.
//!
//! Membership and role checks run in the same SQLite transaction as writes.
//! Each approved row binds the exact immutable content and checksum.
use crate::{
    collaboration::{ChatActor, ChatActorKind},
    Error, Result, TenantRuntime,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS pharos_sa_skill_versions(\
 channel TEXT NOT NULL, skill_id TEXT NOT NULL, version INTEGER NOT NULL,\
 name TEXT NOT NULL, body TEXT NOT NULL, digest TEXT NOT NULL, state TEXT NOT NULL,\
 author TEXT NOT NULL, approver TEXT, request_key TEXT NOT NULL, PRIMARY KEY(channel,skill_id,version), UNIQUE(channel,author,request_key))";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillVersion {
    pub id: String,
    pub version: i64,
    pub name: String,
    pub body: String,
    pub digest: String,
    pub state: String,
}

fn open(runtime: &TenantRuntime) -> Result<Connection> {
    let db = runtime.open_database()?;
    // Opening the collaboration store first ensures its tenant identity was validated.
    runtime.collaboration()?;
    let path = runtime
        .root
        .join("tenants")
        .join(runtime.id.as_str())
        .join("collaboration.sqlite3");
    db.execute(
        "ATTACH DATABASE ?1 AS collaboration",
        [path.to_string_lossy().as_ref()],
    )?;
    Ok(db)
}

fn authorized(db: &Connection, actor: &ChatActor, channel: &str, approve: bool) -> Result<()> {
    if actor.kind != ChatActorKind::User || actor.actor_id != actor.owner_principal_id {
        return Err(Error::NotFound);
    }
    let role: Option<String> = db.query_row(
        "SELECT r.role FROM collaboration.hosted_roles r JOIN collaboration.channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key JOIN collaboration.channels c ON c.id=r.channel_id WHERE r.channel_id=?1 AND r.member_key=?2 AND m.deleted=0 AND c.deleted=0",
        params![channel, actor.member_key()], |row| row.get(0),
    ).optional()?;
    let allowed = match role.as_deref() {
        Some("owner" | "reviewer") => true,
        Some("member") => !approve,
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

/// Hold the channel membership write lock through a cross-store action.
pub struct ChannelOwnerGuard(Connection);

impl Drop for ChannelOwnerGuard {
    fn drop(&mut self) {
        let _ = self.0.execute_batch("ROLLBACK");
    }
}

pub fn lock_channel_owner(
    runtime: &TenantRuntime,
    actor: &ChatActor,
    channel: &str,
) -> Result<ChannelOwnerGuard> {
    if actor.kind != ChatActorKind::User || actor.actor_id != actor.owner_principal_id {
        return Err(Error::NotFound);
    }
    runtime.collaboration()?;
    let path = runtime
        .root
        .join("tenants")
        .join(runtime.id.as_str())
        .join("collaboration.sqlite3");
    let db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let allowed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM hosted_roles r JOIN channel_memberships m ON m.channel_id=r.channel_id AND m.member_id=r.member_key JOIN channels c ON c.id=r.channel_id WHERE r.channel_id=?1 AND r.member_key=?2 AND m.deleted=0 AND c.deleted=0 AND r.role IN ('owner','admin'))", params![channel,actor.member_key()], |r| r.get(0))?;
    if !allowed {
        return Err(Error::NotFound);
    }
    Ok(ChannelOwnerGuard(db))
}

fn valid(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}

pub fn draft(
    runtime: &TenantRuntime,
    actor: &ChatActor,
    channel: &str,
    key: &str,
    id: Option<&str>,
    name: &str,
    body: &str,
) -> Result<SkillVersion> {
    if !valid(channel, 256)
        || !valid(key, 128)
        || !valid(name, 256)
        || !valid(body, 32768)
        || id.is_some_and(|v| Uuid::parse_str(v).is_err())
    {
        return Err(Error::InvalidPath);
    }
    let mut db = open(runtime)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    authorized(&tx, actor, channel, false)?;
    tx.execute_batch(TABLE)?;
    let prior: Option<SkillVersion> = tx.query_row("SELECT skill_id,version,name,body,digest,state FROM pharos_sa_skill_versions WHERE channel=?1 AND author=?2 AND request_key=?3", params![channel,actor.member_key(),key], |r| Ok(SkillVersion { id:r.get(0)?,version:r.get(1)?,name:r.get(2)?,body:r.get(3)?,digest:r.get(4)?,state:r.get(5)? })).optional()?;
    if let Some(prior) = prior {
        if prior.name != name
            || prior.body != body
            || id.is_none() != (prior.version == 1)
            || id.is_some_and(|id| id != prior.id)
        {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        return Ok(prior);
    }
    let existing = id.is_some();
    let id = id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let current: Option<i64> = tx.query_row(
        "SELECT MAX(version) FROM pharos_sa_skill_versions WHERE channel=?1 AND skill_id=?2",
        params![channel, id],
        |r| r.get(0),
    )?;
    if existing && current.is_none() {
        return Err(Error::NotFound);
    }
    let version = current.unwrap_or(0) + 1;
    let digest = hex::encode(Sha256::digest(body.as_bytes()));
    tx.execute(
        "INSERT INTO pharos_sa_skill_versions VALUES(?1,?2,?3,?4,?5,?6,'draft',?7,NULL,?8)",
        params![
            channel,
            id,
            version,
            name,
            body,
            digest,
            actor.member_key(),
            key
        ],
    )?;
    tx.commit()?;
    Ok(SkillVersion {
        id,
        version,
        name: name.into(),
        body: body.into(),
        digest,
        state: "draft".into(),
    })
}

pub fn approve(
    runtime: &TenantRuntime,
    actor: &ChatActor,
    channel: &str,
    id: &str,
    version: i64,
    digest: &str,
) -> Result<()> {
    if !valid(channel, 256) || !valid(id, 256) || version < 1 || digest.len() != 64 {
        return Err(Error::InvalidPath);
    }
    let mut db = open(runtime)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    authorized(&tx, actor, channel, true)?;
    tx.execute_batch(TABLE)?;
    let row: Option<(String, String)> = tx.query_row("SELECT state,digest FROM pharos_sa_skill_versions WHERE channel=?1 AND skill_id=?2 AND version=?3", params![channel,id,version], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
    match row {
        Some((state, found)) if state == "approved" && found == digest => return Ok(()),
        Some((state, found)) if state == "draft" && found == digest => (),
        Some(_) => return Err(Error::Conflict),
        None => return Err(Error::NotFound),
    }
    let (count, bytes): (i64, i64) = tx.query_row("SELECT count(*),coalesce(sum(length(CAST(body AS BLOB))),0) FROM pharos_sa_skill_versions WHERE channel=?1 AND state='approved' AND skill_id!=?2", params![channel,id], |r| Ok((r.get(0)?,r.get(1)?)))?;
    let selected_bytes: i64 = tx.query_row("SELECT length(CAST(body AS BLOB)) FROM pharos_sa_skill_versions WHERE channel=?1 AND skill_id=?2 AND version=?3", params![channel,id,version], |r| r.get(0))?;
    if count >= 32 || bytes + selected_bytes > 131072 {
        return Err(Error::Conflict);
    }
    tx.execute("UPDATE pharos_sa_skill_versions SET state='superseded' WHERE channel=?1 AND skill_id=?2 AND state='approved'", params![channel,id])?;
    tx.execute("UPDATE pharos_sa_skill_versions SET state='approved',approver=?4 WHERE channel=?1 AND skill_id=?2 AND version=?3", params![channel,id,version,actor.member_key()])?;
    tx.commit()?;
    Ok(())
}

pub fn list(
    runtime: &TenantRuntime,
    actor: &ChatActor,
    channel: &str,
) -> Result<Vec<SkillVersion>> {
    let mut db = open(runtime)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    authorized(&tx, actor, channel, false)?;
    let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pharos_sa_skill_versions')", [], |r| r.get(0))?;
    if !exists {
        return Ok(Vec::new());
    }
    let mut q = tx.prepare("SELECT skill_id,version,name,body,digest,state FROM pharos_sa_skill_versions WHERE channel=?1 ORDER BY skill_id,version")?;
    let values = q
        .query_map([channel], |r| {
            Ok(SkillVersion {
                id: r.get(0)?,
                version: r.get(1)?,
                name: r.get(2)?,
                body: r.get(3)?,
                digest: r.get(4)?,
                state: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    tx.commit()?;
    Ok(values)
}

/// Call only after revalidating the current agent and channel authorization.
pub fn approved_instructions(db: &Connection, channel: &str) -> Result<Vec<String>> {
    let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pharos_sa_skill_versions')", [], |r| r.get(0))?;
    if !exists {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare("SELECT body,digest FROM pharos_sa_skill_versions WHERE channel=?1 AND state='approved' ORDER BY skill_id")?;
    let entries = stmt
        .query_map([channel], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    entries
        .into_iter()
        .map(|(body, digest)| {
            if hex::encode(Sha256::digest(body.as_bytes())) != digest {
                return Err(Error::UnsupportedDatabase);
            }
            Ok(body)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};

    fn user(id: &str, membership: &str) -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: membership.into(),
            session_ref: None,
        }
    }

    #[test]
    fn versions_are_scoped_authorized_durable_and_bound_to_approved_content() {
        let root = tempfile::tempdir().unwrap();
        let catalog = TenantCatalog::initialize(root.path().join("server")).unwrap();
        let runtime = catalog
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let other_runtime = catalog
            .bootstrap(&TenantId::parse("tenant-b").unwrap())
            .unwrap();
        let store = runtime.initialize_collaboration().unwrap();
        other_runtime.initialize_collaboration().unwrap();
        let owner = user("owner", "owner-membership");
        let member = user("member", "member-membership");
        let reviewer = user("reviewer", "reviewer-membership");
        let rejoined = user("member", "new-membership");
        let channel = store
            .create_channel(&owner, "channel-key", "Channel")
            .unwrap()
            .channel_id;
        let other_channel = store
            .create_channel(&owner, "other-key", "Other")
            .unwrap()
            .channel_id;
        store
            .set_member(&owner, &channel, &member, "member", true)
            .unwrap();
        store
            .set_member(&owner, &channel, &reviewer, "reviewer", true)
            .unwrap();
        assert!(lock_channel_owner(&runtime, &member, &channel).is_err());
        assert!(lock_channel_owner(&runtime, &rejoined, &channel).is_err());
        drop(lock_channel_owner(&runtime, &owner, &channel).unwrap());
        let first = draft(
            &runtime,
            &member,
            &channel,
            "request-1",
            None,
            "rules",
            "first version",
        )
        .unwrap();
        assert_eq!(
            draft(
                &runtime,
                &member,
                &channel,
                "request-1",
                None,
                "rules",
                "first version"
            )
            .unwrap(),
            first
        );
        assert!(draft(
            &runtime,
            &member,
            &channel,
            "request-1",
            None,
            "rules",
            "changed"
        )
        .is_err());
        assert!(approve(
            &runtime,
            &member,
            &channel,
            &first.id,
            first.version,
            &first.digest
        )
        .is_err());
        assert!(approve(
            &runtime,
            &owner,
            &other_channel,
            &first.id,
            first.version,
            &first.digest
        )
        .is_err());
        assert!(approve(
            &runtime,
            &owner,
            &channel,
            &first.id,
            first.version,
            &"0".repeat(64)
        )
        .is_err());
        assert!(list(&runtime, &rejoined, &channel).is_err());
        assert!(list(&other_runtime, &owner, &channel).is_err());
        assert!(
            approved_instructions(&runtime.open_database().unwrap(), &channel)
                .unwrap()
                .is_empty()
        );
        approve(
            &runtime,
            &owner,
            &channel,
            &first.id,
            first.version,
            &first.digest,
        )
        .unwrap();
        approve(
            &runtime,
            &owner,
            &channel,
            &first.id,
            first.version,
            &first.digest,
        )
        .unwrap();
        let second = draft(
            &runtime,
            &member,
            &channel,
            "request-2",
            Some(&first.id),
            "rules",
            "second version",
        )
        .unwrap();
        assert_eq!(second.version, 2);
        assert_eq!(
            approved_instructions(&runtime.open_database().unwrap(), &channel).unwrap(),
            ["first version"]
        );
        approve(
            &runtime,
            &reviewer,
            &channel,
            &second.id,
            second.version,
            &second.digest,
        )
        .unwrap();
        drop(store);
        let reopened = catalog
            .resolve(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        assert_eq!(
            approved_instructions(&reopened.open_database().unwrap(), &channel).unwrap(),
            ["second version"]
        );
        assert_eq!(
            list(&reopened, &owner, &channel)
                .unwrap()
                .iter()
                .map(|v| v.state.as_str())
                .collect::<Vec<_>>(),
            ["superseded", "approved"]
        );
        reopened
            .open_database()
            .unwrap()
            .execute(
                "UPDATE pharos_sa_skill_versions SET body='tampered' WHERE version=2",
                [],
            )
            .unwrap();
        assert!(approved_instructions(&reopened.open_database().unwrap(), &channel).is_err());
    }
}
