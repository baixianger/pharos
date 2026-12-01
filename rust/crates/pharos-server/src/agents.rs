//! Explicit tenant Agent credential registry. User authentication and the live
//! membership authority are supplied by the host, never by an HTTP body.
use crate::{Error, Result, TenantRuntime};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const SCHEMA: &str = "CREATE TABLE ag_meta(version INTEGER NOT NULL);\
 CREATE TABLE ag_agent(id TEXT PRIMARY KEY, name TEXT NOT NULL, owner TEXT NOT NULL, membership TEXT NOT NULL, provider TEXT, session_ref TEXT, expires INTEGER NOT NULL, revoked INTEGER NOT NULL, digest BLOB NOT NULL UNIQUE);\
 CREATE TABLE ag_cap(agent_id TEXT NOT NULL REFERENCES ag_agent(id), capability TEXT NOT NULL, PRIMARY KEY(agent_id,capability));";
pub const CAPABILITIES: &[&str] = &[
    "channel.read",
    "channel.post",
    "task.create",
    "task.dispatch",
    "review.request",
    "feedback.submit",
];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub membership: String,
    pub provider: Option<String>,
    pub session_ref: Option<String>,
    pub expires: i64,
    pub revoked: bool,
    pub capabilities: Vec<String>,
}
/// An opaque proof issued only from an actual registry credential lookup.
/// Never contains a bearer token and cannot be constructed or deserialized.
#[derive(Clone)]
pub struct AgentProof { tenant:String, agent:Agent, digest:Vec<u8>, capability:String }
impl AgentProof {
    pub(crate) fn capability(&self)->&str { &self.capability }
    pub(crate) fn owner(&self)->&str { &self.agent.owner }
    pub(crate) fn membership(&self)->&str { &self.agent.membership }
    pub(crate) fn actor(&self)->crate::collaboration::ChatActor {
        crate::collaboration::ChatActor { kind:crate::collaboration::ChatActorKind::Agent,actor_id:self.agent.id.clone(),owner_principal_id:self.agent.owner.clone(),membership_instance:self.agent.membership.clone(),session_ref:self.agent.session_ref.clone() }
    }
}
/// Held until the actual collaboration transaction finishes.
pub(crate) struct AgentEffectGuard { _db:Connection }
/// This must be constructed only from the host's authenticated user session.
pub struct User<'a> {
    pub principal: &'a str,
    pub membership: &'a str,
}
/// Live checks return false on unavailable as well as denied. The host should
/// separately expose service unavailability without exposing credentials.
pub trait Authority {
    fn membership_current(&self, tenant: &str, principal: &str, membership: &str) -> bool;
    fn is_admin(&self, tenant: &str, principal: &str, membership: &str) -> bool;

    /// Dispatch an already authorized, durably fenced desktop operation.
    fn desktop_control(
        &self,
        _tenant: &str,
        _node: &str,
        _owner: &str,
        _owner_member_key: &str,
        _operation: &str,
        _request: pharos_protocol::node_stream::NodeDesktopControlRequest,
    ) -> std::result::Result<pharos_protocol::node_stream::NodeDesktopControlResult, DesktopControlError> {
        Err(DesktopControlError::Unavailable)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopControlError {
    /// The operation was rejected before dispatch and has a definite outcome.
    Rejected(String),
    /// The operation could have reached the Node and must not be retried.
    Unknown,
    /// The bridge is unavailable before dispatch.
    Unavailable,
}
pub struct Registry {
    db: Connection,
    tenant: String,
}
fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Conflict)?
        .as_secs() as i64)
}
fn valid(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
/// Shared deterministic Local/PG shape rules. Authority and live expiry are
/// separately checked under each backend's effect transaction.
pub(crate) fn validate_registration(name:&str,owner:&str,membership:&str,provider:Option<&str>,session_ref:Option<&str>,expires:i64,capabilities:&[String],clock:i64)->Result<Vec<String>> {
 if !valid(name,200)||!valid(owner,512)||!valid(membership,512)||expires<=clock||expires>clock.checked_add(365*86400).ok_or(Error::InvalidPath)?||capabilities.is_empty()||capabilities.len()>CAPABILITIES.len()||capabilities.iter().any(|c|!CAPABILITIES.contains(&c.as_str()))||provider.is_some_and(|s|!valid(s,128))||session_ref.is_some_and(|s|!valid(s,512))||(session_ref.is_some()&&provider.is_none()){return Err(Error::InvalidPath)}
 let mut result=capabilities.to_vec();result.sort();result.dedup();if result.len()!=capabilities.len(){return Err(Error::Conflict)}Ok(result)
}

#[cfg(test)]
mod shared_registration_contract_tests {
    use super::*;

    #[test]
    fn registration_accepts_all_existing_capabilities_and_sorts_them() {
        let input = CAPABILITIES.iter().rev().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let validated = validate_registration("agent", "user", "membership", Some("provider"), Some("session"), 101, &input, 100).unwrap();
        let mut expected = input;
        expected.sort();
        assert_eq!(validated, expected);
    }

    #[test]
    fn registration_rejects_invalid_expiry_duplicates_and_unbound_session() {
        let one = vec!["channel.read".to_owned()];
        assert!(validate_registration("agent", "user", "membership", None, None, 100, &one, 100).is_err());
        assert!(validate_registration("agent", "user", "membership", None, Some("session"), 101, &one, 100).is_err());
        assert!(matches!(validate_registration("agent", "user", "membership", None, None, 101, &[one[0].clone(), one[0].clone()], 100), Err(Error::Conflict)));
        assert!(validate_registration("agent", "user", "membership", None, None, 101, &["unknown".to_owned()], 100).is_err());
    }
}

fn schema(db: &Connection) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='ag_' OR substr(tbl_name,1,3)='ag_' ORDER BY type,name")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
impl Registry {
    pub fn tenant_id(&self) -> &str {
        &self.tenant
    }
    /// Explicit provisioning only; open never repairs or implicitly initializes.
    pub fn initialize(runtime: &TenantRuntime) -> Result<Self> {
        let mut db = runtime.open_database()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !schema(&tx)?.is_empty() {
            return Err(Error::UnsupportedDatabase);
        }
        tx.execute_batch(SCHEMA)?;
        tx.execute("INSERT INTO ag_meta VALUES(1)", [])?;
        tx.commit()?;
        Ok(Self {
            db,
            tenant: runtime.id().as_str().into(),
        })
    }
    pub fn open(runtime: &TenantRuntime) -> Result<Self> {
        let db = runtime.open_database()?;
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(SCHEMA)?;
        if schema(&db)? != schema(&expected)? {
            return Err(Error::UnsupportedDatabase);
        }
        let versions = {
            let mut q = db.prepare("SELECT version FROM ag_meta")?;
            let rows = q
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        if versions != [1] {
            return Err(Error::UnsupportedDatabase);
        }
        Ok(Self {
            db,
            tenant: runtime.id().as_str().into(),
        })
    }
    fn authorize(
        &self,
        auth: &impl Authority,
        actor: &User<'_>,
        owner: &str,
        membership: &str,
    ) -> Result<()> {
        if !auth.membership_current(&self.tenant, actor.principal, actor.membership)
            || !auth.membership_current(&self.tenant, owner, membership)
            || (actor.principal != owner
                && !auth.is_admin(&self.tenant, actor.principal, actor.membership))
        {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    /// Token returned once; do not log or persist the returned string.
    pub fn register(
        &mut self,
        auth: &impl Authority,
        actor: &User<'_>,
        name: &str,
        provider: Option<&str>,
        session_ref: Option<&str>,
        expires: i64,
        capabilities: &[String],
    ) -> Result<(Agent, String)> {
        let owner = actor.principal;
        let membership = actor.membership;
        self.authorize(auth, actor, owner, membership)?;
        let caps = validate_registration(name,owner,membership,provider,session_ref,expires,capabilities,now()?)?;
        let id = Uuid::new_v4().to_string();
        let mut random = [0u8; 32];
        OsRng.fill_bytes(&mut random);
        let token = format!("pha1_{}", hex::encode(random));
        let digest = Sha256::digest(token.as_bytes());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO ag_agent VALUES(?1,?2,?3,?4,?5,?6,?7,0,?8)",
            params![
                id,
                name,
                owner,
                membership,
                provider,
                session_ref,
                expires,
                digest.as_slice()
            ],
        )?;
        for cap in &caps {
            tx.execute("INSERT INTO ag_cap VALUES(?1,?2)", params![id, cap])?;
        }
        tx.commit()?;
        Ok((
            Agent {
                id,
                name: name.into(),
                owner: owner.into(),
                membership: membership.into(),
                provider: provider.map(str::to_owned),
                session_ref: session_ref.map(str::to_owned),
                expires,
                revoked: false,
                capabilities: caps,
            },
            token,
        ))
    }
    fn by_id(&self, id: &str) -> Result<Agent> {
        let mut a:Agent=self.db.query_row("SELECT id,name,owner,membership,provider,session_ref,expires,revoked FROM ag_agent WHERE id=?1",[id],|r|Ok(Agent{id:r.get(0)?,name:r.get(1)?,owner:r.get(2)?,membership:r.get(3)?,provider:r.get(4)?,session_ref:r.get(5)?,expires:r.get(6)?,revoked:r.get(7)?,capabilities:vec![]})).optional()?.ok_or(Error::NotFound)?;
        let mut q = self
            .db
            .prepare("SELECT capability FROM ag_cap WHERE agent_id=?1 ORDER BY capability")?;
        a.capabilities = q
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(a)
    }
    pub fn list(&self, auth: &impl Authority, actor: &User<'_>) -> Result<Vec<Agent>> {
        if !auth.membership_current(&self.tenant, actor.principal, actor.membership) {
            return Err(Error::NotFound);
        }
        let admin = auth.is_admin(&self.tenant, actor.principal, actor.membership);
        let mut q = self
            .db
            .prepare("SELECT id FROM ag_agent WHERE owner=?1 OR ?2 ORDER BY id")?;
        let ids = q
            .query_map(params![actor.principal, admin], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| self.by_id(id)).collect()
    }
    pub fn revoke(&mut self, auth: &impl Authority, actor: &User<'_>, id: &str) -> Result<()> {
        let agent = self.by_id(id)?;
        if !auth.membership_current(&self.tenant, actor.principal, actor.membership)
            || (actor.principal != agent.owner
                && !auth.is_admin(&self.tenant, actor.principal, actor.membership))
        {
            return Err(Error::NotFound);
        }
        if self
            .db
            .execute("UPDATE ag_agent SET revoked=1 WHERE id=?1", [id])?
            != 1
        {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    /// Preflight for Channel membership enrollment. This is not an authorized
    /// actor; the caller must independently verify live owner membership.
    pub fn candidate_by_id(&self, id: &str) -> Result<Agent> {
        let agent = self.by_id(id)?;
        if agent.revoked || agent.expires <= now()? {
            return Err(Error::NotFound);
        }
        Ok(agent)
    }
    /// Internal authentication preflight only. The returned record is not an
    /// authorized actor until the caller verifies its live membership instance.
    pub fn credential_candidate(&self, token: &str) -> Result<Agent> {
        if token.len() != 69
            || !token.starts_with("pha1_")
            || !token[5..]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::NotFound);
        }
        let hash = Sha256::digest(token.as_bytes());
        let id: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM ag_agent WHERE digest=?1",
                [hash.as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        let a = self.by_id(&id.ok_or(Error::NotFound)?)?;
        if a.revoked || a.expires <= now()? {
            return Err(Error::NotFound);
        }
        Ok(a)
    }
    /// Issue proof for a route-specific, already requested Channel capability.
    /// Owner membership is rechecked independently under the identity lock.
    pub fn credential_proof(&self,token:&str,capability:&str)->Result<AgentProof> {
        if !matches!(capability,"channel.read"|"channel.post"|"task.create") { return Err(Error::NotFound); }
        let agent=self.credential_candidate(token)?;
        if !agent.capabilities.iter().any(|c|c==capability) { return Err(Error::NotFound); }
        Ok(AgentProof {tenant:self.tenant.clone(),agent,digest:Sha256::digest(token.as_bytes()).to_vec(),capability:capability.to_owned()})
    }
    pub(crate) fn begin_effect_gate(runtime:&TenantRuntime,proof:&AgentProof,token:&str)->Result<AgentEffectGuard> {
        if runtime.id().as_str()!=proof.tenant {return Err(Error::NotFound);}
        let registry=Self::open(runtime)?;
        registry.db.busy_timeout(std::time::Duration::from_secs(2))?;
        registry.db.execute_batch("BEGIN IMMEDIATE")?;
        let marker:String=registry.db.query_row("SELECT token FROM pharos_provision_marker",[],|r|r.get(0))?;
        let marker_count:i64=registry.db.query_row("SELECT count(*) FROM pharos_provision_marker",[],|r|r.get(0))?;
        if marker_count!=1 || marker!=token {return Err(Error::InvalidPath)}
        let found:Option<(String,String,Option<String>,i64,i64)>=registry.db.query_row(
            "SELECT owner,membership,session_ref,expires,revoked FROM ag_agent WHERE id=?1 AND digest=?2",
            params![proof.agent.id,proof.digest],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        let Some((owner,membership,session,expires,revoked))=found else{return Err(Error::NotFound)};
        let cap:bool=registry.db.query_row("SELECT EXISTS(SELECT 1 FROM ag_cap WHERE agent_id=?1 AND capability=?2)",params![proof.agent.id,proof.capability],|r|r.get(0))?;
        if owner!=proof.agent.owner || membership!=proof.agent.membership || session!=proof.agent.session_ref || revoked!=0 || expires<=now()? || !cap {return Err(Error::NotFound)}
        Ok(AgentEffectGuard {_db:registry.db})
    }
    /// Resolve only after rechecking the live owner membership.
    pub fn resolve(&self, auth: &impl Authority, token: &str) -> Result<Agent> {
        let a = self.credential_candidate(token)?;
        if !auth.membership_current(&self.tenant, &a.owner, &a.membership) {
            return Err(Error::NotFound);
        }
        Ok(a)
    }
}
