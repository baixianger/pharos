//! Explicit, tenant-scoped feedback publication journal.
//! The host authenticates actors, validates channel membership and supplies the
//! configured target. No credential, prompt history or local path is accepted here.
use crate::{Error, Result, TenantRuntime};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const SCHEMA: &str = "CREATE TABLE fb_meta(version INTEGER NOT NULL, scan_cursor INTEGER NOT NULL, return_cursor INTEGER NOT NULL, ack_cursor INTEGER NOT NULL);\
 CREATE TABLE fb_submission(receipt TEXT PRIMARY KEY, channel TEXT NOT NULL, actor_kind TEXT NOT NULL, actor_id TEXT NOT NULL, owner TEXT NOT NULL, membership TEXT NOT NULL, request_key TEXT NOT NULL, payload_hash BLOB NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, source_thread TEXT, review_thread TEXT, return_to_thread INTEGER NOT NULL, repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL, repo_id INTEGER NOT NULL, config_revision TEXT NOT NULL, review_required INTEGER NOT NULL, state TEXT NOT NULL, issue_number INTEGER, issue_url TEXT, issue_node_id TEXT, approval_state TEXT NOT NULL DEFAULT 'none', UNIQUE(channel,actor_kind,actor_id,membership,request_key));\
 CREATE TABLE fb_security_attempt(attempt_id TEXT PRIMARY KEY, receipt TEXT NOT NULL REFERENCES fb_submission(receipt), channel TEXT NOT NULL, requester TEXT NOT NULL, membership TEXT NOT NULL, request_key TEXT NOT NULL, review_thread TEXT NOT NULL, previous_request TEXT, payload_hash BLOB NOT NULL, config_revision TEXT NOT NULL, human_request TEXT, active INTEGER NOT NULL, UNIQUE(receipt,requester,membership,request_key)); CREATE UNIQUE INDEX fb_security_active ON fb_security_attempt(receipt) WHERE active=1; CREATE TABLE fb_classification(receipt TEXT PRIMARY KEY REFERENCES fb_submission(receipt), security_class TEXT NOT NULL); CREATE TABLE fb_review_views(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), request_id TEXT NOT NULL, principal TEXT NOT NULL, membership TEXT NOT NULL, payload_hash BLOB NOT NULL, PRIMARY KEY(receipt,request_id,principal,membership));\
 CREATE TABLE fb_verified_event(repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL, repo_id INTEGER NOT NULL, issue_number INTEGER NOT NULL, delivery TEXT NOT NULL, event_hash BLOB NOT NULL, kind TEXT NOT NULL, link_cursor TEXT NOT NULL DEFAULT '', link_state TEXT NOT NULL DEFAULT 'pending', PRIMARY KEY(repo_id,delivery), UNIQUE(repo_id,event_hash));\
 CREATE TABLE fb_event_action(repo_id INTEGER NOT NULL, delivery TEXT NOT NULL, action TEXT NOT NULL, PRIMARY KEY(repo_id,delivery), FOREIGN KEY(repo_id,delivery) REFERENCES fb_verified_event(repo_id,delivery)); CREATE TABLE fb_inbound(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), delivery TEXT NOT NULL, event_hash BLOB NOT NULL, kind TEXT NOT NULL, PRIMARY KEY(receipt,delivery));\
 CREATE TABLE fb_return(receipt TEXT NOT NULL REFERENCES fb_submission(receipt), delivery TEXT NOT NULL, state TEXT NOT NULL, PRIMARY KEY(receipt,delivery));";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub kind: String,
    pub id: String,
    pub owner: String,
    pub membership: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub owner: String,
    pub repo: String,
    pub repository_id: i64,
    pub revision: String,
    pub review_required: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityClass {
    PublicFeedback,
    PrivateSecurity,
}
impl SecurityClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::PublicFeedback => "public_feedback",
            Self::PrivateSecurity => "private_security",
        }
    }
    fn from_db(value: &str) -> rusqlite::Result<Self> {
        match value {
            "public_feedback" => Ok(Self::PublicFeedback),
            "private_security" => Ok(Self::PrivateSecurity),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Submission {
    pub security_class: SecurityClass,
    pub title: String,
    pub body: String,
    pub source_thread: Option<String>,
    pub review_thread: Option<String>,
    pub return_to_thread: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub id: String,
    pub state: String,
    pub issue_number: Option<u64>,
    pub issue_url: Option<String>,
    pub source_thread: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ReviewPayload {
    pub security_class: SecurityClass,
    pub actor: Actor,
    pub title: String,
    pub body: String,
    pub source_thread: Option<String>,
    pub review_thread: Option<String>,
    pub return_to_thread: bool,
    pub target: Target,
    pub payload_hash: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub receipt: String,
    pub channel: String,
    pub actor: Actor,
    pub source_thread: Option<String>,
    pub review_thread: Option<String>,
    pub payload_hash: Vec<u8>,
    pub target: Target,
}
/// Verified provider event already linked to this exact published receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityAttempt {
    pub id: String,
    pub receipt: String,
    pub channel: String,
    pub requester: String,
    pub membership: String,
    pub review_thread: String,
    pub previous_request: Option<String>,
    pub payload_hash: Vec<u8>,
    pub config_revision: String,
    pub human_request: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductCandidate {
    pub receipt: String,
    pub payload_hash: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIssueEvent {
    pub receipt: String,
    pub repository_id: i64,
    pub repository_owner: String,
    pub repository_name: String,
    pub config_revision: String,
    pub issue_number: u64,
    pub delivery: String,
    pub event_hash: Vec<u8>,
    pub kind: String,
    pub action: String,
}
#[derive(Clone, Debug)]
pub struct Publication {
    pub receipt: String,
    pub title: String,
    pub body: String,
    pub target: Target,
}
/// Recheck live principal/agent, current membership, exact channel and optional
/// source Thread. Host must fail closed when auth is unavailable.
pub trait Authority {
    fn allowed(
        &self,
        tenant: &str,
        actor: &Actor,
        channel: &str,
        source_thread: Option<&str>,
    ) -> bool;
}
fn valid(v: &str, n: usize) -> bool {
    !v.trim().is_empty() && v.len() <= n && !v.chars().any(char::is_control)
}
fn content(v: &str, n: usize) -> bool {
    !v.trim().is_empty()
        && v.len() <= n
        && !v
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
}
fn schemas(db: &Connection) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,3)='fb_' OR substr(tbl_name,1,3)='fb_' ORDER BY type,name")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
pub struct Ledger {
    db: Connection,
    tenant: String,
}
impl Ledger {
    pub fn tenant_id(&self) -> &str {
        &self.tenant
    }
    pub fn initialize(rt: &TenantRuntime) -> Result<Self> {
        let mut db = rt.open_database()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !schemas(&tx)?.is_empty() {
            return Err(Error::UnsupportedDatabase);
        }
        tx.execute_batch(SCHEMA)?;
        tx.execute("INSERT INTO fb_meta VALUES(3,0,0,0)", [])?;
        tx.commit()?;
        Ok(Self {
            db,
            tenant: rt.id().as_str().into(),
        })
    }
    pub fn open(rt: &TenantRuntime) -> Result<Self> {
        let db = rt.open_database()?;
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(SCHEMA)?;
        if schemas(&db)? != schemas(&expected)? {
            return Err(Error::UnsupportedDatabase);
        }
        let mut q = db.prepare("SELECT version FROM fb_meta")?;
        let versions = q
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        if versions != [3] {
            return Err(Error::UnsupportedDatabase);
        }
        Ok(Self {
            db,
            tenant: rt.id().as_str().into(),
        })
    }
    pub fn submit(
        &mut self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        target: &Target,
        key: &str,
        input: &Submission,
    ) -> Result<Receipt> {
        if !matches!(actor.kind.as_str(), "user" | "agent")
            || !valid(&actor.id, 256)
            || !valid(&actor.owner, 256)
            || !valid(&actor.membership, 256)
            || !valid(channel, 256)
            || !valid(key, 128)
            || !valid(&target.owner, 100)
            || !valid(&target.repo, 100)
            || target.repository_id <= 0
            || !valid(&target.revision, 256)
            || !content(&input.title, 256)
            || !content(&input.body, 16384)
            || input.source_thread.as_ref().is_some_and(|s| !valid(s, 256))
            || (input.return_to_thread && input.source_thread.is_none())
            || (target.review_required
                && input.security_class == SecurityClass::PublicFeedback
                && input.review_thread.is_none())
            || input.review_thread.as_ref().is_some_and(|s| !valid(s, 256))
        {
            return Err(Error::InvalidPath);
        }
        if !authority.allowed(&self.tenant, actor, channel, input.source_thread.as_deref())
            || !authority.allowed(&self.tenant, actor, channel, input.review_thread.as_deref())
        {
            return Err(Error::NotFound);
        }
        let mut hash = Sha256::new();
        for v in [
            &input.title,
            &input.body,
            &input.source_thread.clone().unwrap_or_default(),
            &input.review_thread.clone().unwrap_or_default(),
            &target.owner,
            &target.repo,
            &target.revision,
        ] {
            hash.update((v.len() as u64).to_be_bytes());
            hash.update(v.as_bytes());
        }
        hash.update(input.security_class.as_str().as_bytes());
        hash.update(target.repository_id.to_be_bytes());
        hash.update([
            u8::from(input.return_to_thread),
            u8::from(target.review_required),
        ]);
        let digest = hash.finalize();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Reusing the same private payload under a fresh key cannot clear its
        // classification. This exact-match fence is not content scanning.
        if input.security_class == SecurityClass::PublicFeedback {
            let private: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_submission s JOIN fb_classification f ON f.receipt=s.receipt WHERE s.channel=?1 AND s.title=?2 AND s.body=?3 AND s.actor_kind=?4 AND s.actor_id=?5 AND s.membership=?6 AND f.security_class='private_security')", params![channel,input.title,input.body,actor.kind,actor.id,actor.membership], |r|r.get(0))?;
            if private {
                return Err(Error::Conflict);
            }
        }
        let prior: Option<(String,Vec<u8>)>=tx.query_row("SELECT receipt,payload_hash FROM fb_submission WHERE channel=?1 AND actor_kind=?2 AND actor_id=?3 AND membership=?4 AND request_key=?5",params![channel,actor.kind,actor.id,actor.membership,key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let id = if let Some((id, old)) = prior {
            if old.as_slice() != digest.as_slice() {
                return Err(Error::Conflict);
            }
            id
        } else {
            let id = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO fb_submission(receipt,channel,actor_kind,actor_id,owner,membership,request_key,payload_hash,title,body,source_thread,review_thread,return_to_thread,repo_owner,repo_name,config_revision,review_required,repo_id,state) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,'accepted')",params![id,channel,actor.kind,actor.id,actor.owner,actor.membership,key,digest.as_slice(),input.title,input.body,input.source_thread,input.review_thread,input.return_to_thread,target.owner,target.repo,target.revision,target.review_required,target.repository_id])?;
            tx.execute(
                "INSERT INTO fb_classification VALUES(?1,?2)",
                params![id, input.security_class.as_str()],
            )?;
            id
        };
        tx.commit()?;
        self.get(authority, actor, channel, &id)
    }
    pub fn get(
        &self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
    ) -> Result<Receipt> {
        let row:Option<(String,String,String,String,Option<String>,String,Option<i64>,Option<String>)>=self.db.query_row("SELECT actor_kind,actor_id,owner,membership,source_thread,state,issue_number,issue_url FROM fb_submission WHERE receipt=?1 AND channel=?2",params![id,channel],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let (kind, actor_id, owner, membership, source, state, number, url) =
            row.ok_or(Error::NotFound)?;
        if (
            kind.as_str(),
            actor_id.as_str(),
            owner.as_str(),
            membership.as_str(),
        ) != (
            actor.kind.as_str(),
            actor.id.as_str(),
            actor.owner.as_str(),
            actor.membership.as_str(),
        ) || !authority.allowed(&self.tenant, actor, channel, source.as_deref())
        {
            return Err(Error::NotFound);
        }
        Ok(Receipt {
            id: id.into(),
            state,
            issue_number: number.map(|n| n as u64),
            issue_url: url,
            source_thread: source,
        })
    }
    /// Host-only queue enumeration: caller must recheck each source actor and
    /// current configured target before beginning any external operation.
    pub fn accepted(&mut self, limit: u32) -> Result<Vec<Candidate>> {
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cursor: i64 = tx.query_row("SELECT scan_cursor FROM fb_meta", [], |r| r.get(0))?;
        fn read(
            tx: &rusqlite::Transaction<'_>,
            cursor: i64,
            limit: u32,
        ) -> Result<Vec<(i64, Candidate)>> {
            let mut q=tx.prepare("SELECT rowid,receipt,channel,actor_kind,actor_id,owner,membership,source_thread,payload_hash,repo_owner,repo_name,config_revision,review_required,review_thread,repo_id FROM fb_submission WHERE state='accepted' AND rowid>?1 ORDER BY rowid LIMIT ?2")?;
            let rows = q
                .query_map(params![cursor, limit], |r| {
                    Ok((
                        r.get(0)?,
                        Candidate {
                            receipt: r.get(1)?,
                            channel: r.get(2)?,
                            actor: Actor {
                                kind: r.get(3)?,
                                id: r.get(4)?,
                                owner: r.get(5)?,
                                membership: r.get(6)?,
                            },
                            source_thread: r.get(7)?,
                            review_thread: r.get(13)?,
                            payload_hash: r.get(8)?,
                            target: Target {
                                owner: r.get(9)?,
                                repo: r.get(10)?,
                                revision: r.get(11)?,
                                review_required: r.get(12)?,
                                repository_id: r.get(14)?,
                            },
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        }
        let mut rows = read(&tx, cursor, limit)?;
        if rows.is_empty() && cursor != 0 {
            rows = read(&tx, 0, limit)?;
        }
        let next = rows.last().map(|r| r.0).unwrap_or(0);
        tx.execute("UPDATE fb_meta SET scan_cursor=?1", [next])?;
        tx.commit()?;
        Ok(rows.into_iter().map(|(_, candidate)| candidate).collect())
    }
    /// Bounded, persistent round-robin scan of publications with outstanding
    /// explicitly consented Thread returns. No task or chat is created here.
    pub fn return_candidates(&mut self, limit: u32) -> Result<Vec<Candidate>> {
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cursor: i64 = tx.query_row("SELECT return_cursor FROM fb_meta", [], |r| r.get(0))?;
        fn read(
            tx: &rusqlite::Transaction<'_>,
            cursor: i64,
            limit: u32,
        ) -> Result<Vec<(i64, Candidate)>> {
            let mut q=tx.prepare("SELECT s.rowid,s.receipt,s.channel,s.actor_kind,s.actor_id,s.owner,s.membership,s.source_thread,s.payload_hash,s.repo_owner,s.repo_name,s.config_revision,s.review_required,s.review_thread,s.repo_id FROM fb_submission s WHERE s.rowid>?1 AND EXISTS(SELECT 1 FROM fb_return r WHERE r.receipt=s.receipt AND r.state='pending') ORDER BY s.rowid LIMIT ?2")?;
            let rows = q
                .query_map(params![cursor, limit], |r| {
                    Ok((
                        r.get(0)?,
                        Candidate {
                            receipt: r.get(1)?,
                            channel: r.get(2)?,
                            actor: Actor {
                                kind: r.get(3)?,
                                id: r.get(4)?,
                                owner: r.get(5)?,
                                membership: r.get(6)?,
                            },
                            source_thread: r.get(7)?,
                            review_thread: r.get(13)?,
                            payload_hash: r.get(8)?,
                            target: Target {
                                owner: r.get(9)?,
                                repo: r.get(10)?,
                                revision: r.get(11)?,
                                review_required: r.get(12)?,
                                repository_id: r.get(14)?,
                            },
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        }
        let mut rows = read(&tx, cursor, limit)?;
        if rows.is_empty() && cursor != 0 {
            rows = read(&tx, 0, limit)?;
        }
        tx.execute(
            "UPDATE fb_meta SET return_cursor=?1",
            [rows.last().map(|r| r.0).unwrap_or(0)],
        )?;
        tx.commit()?;
        Ok(rows.into_iter().map(|(_, candidate)| candidate).collect())
    }
    /// Trusted adapter only: callers must independently validate the exact
    /// HumanRequest, original creator and current reviewer before returning it.
    pub fn review_payload(&self, channel: &str, id: &str) -> Result<ReviewPayload> {
        self.db.query_row("SELECT actor_kind,actor_id,owner,membership,title,body,source_thread,return_to_thread,repo_owner,repo_name,config_revision,payload_hash,review_required,review_thread,repo_id,(SELECT security_class FROM fb_classification WHERE receipt=fb_submission.receipt) FROM fb_submission WHERE receipt=?1 AND channel=?2",params![id,channel],|r|Ok(ReviewPayload{security_class:SecurityClass::from_db(&r.get::<_,String>(15)?)?,actor:Actor{kind:r.get(0)?,id:r.get(1)?,owner:r.get(2)?,membership:r.get(3)?},title:r.get(4)?,body:r.get(5)?,source_thread:r.get(6)?,review_thread:r.get(13)?,return_to_thread:r.get(7)?,target:Target{owner:r.get(8)?,repo:r.get(9)?,revision:r.get(10)?,review_required:r.get(12)?,repository_id:r.get(14)?},payload_hash:r.get(11)?})).optional()?.ok_or(Error::NotFound)
    }
    /// Trusted adapter only. Prior decision authorization is checked by the
    /// caller against the immutable canonical HumanRequest immediately before
    /// this transaction; no user-supplied bool is accepted as evidence.
    pub fn security_attempt(&self, receipt: &str) -> Result<Option<SecurityAttempt>> {
        self.db.query_row("SELECT attempt_id,receipt,channel,requester,membership,review_thread,previous_request,payload_hash,config_revision,human_request FROM fb_security_attempt WHERE receipt=?1 AND active=1",[receipt],|r|Ok(SecurityAttempt{id:r.get(0)?,receipt:r.get(1)?,channel:r.get(2)?,requester:r.get(3)?,membership:r.get(4)?,review_thread:r.get(5)?,previous_request:r.get(6)?,payload_hash:r.get(7)?,config_revision:r.get(8)?,human_request:r.get(9)?})).optional().map_err(Into::into)
    }
    pub fn reserve_security_attempt(
        &mut self,
        channel: &str,
        receipt: &str,
        requester: &str,
        membership: &str,
        key: &str,
        thread: &str,
        previous: Option<&str>,
        hash: &[u8],
        revision: &str,
    ) -> Result<SecurityAttempt> {
        if !valid(channel, 256)
            || !valid(receipt, 256)
            || !valid(requester, 256)
            || !valid(membership, 256)
            || !valid(key, 128)
            || !valid(thread, 256)
            || previous.is_some_and(|p| !valid(p, 256))
            || hash.len() != 32
            || !valid(revision, 256)
        {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior:Option<(String,String,Option<String>,Vec<u8>,String)>=tx.query_row("SELECT attempt_id,review_thread,previous_request,payload_hash,config_revision FROM fb_security_attempt WHERE receipt=?1 AND requester=?2 AND membership=?3 AND request_key=?4",params![receipt,requester,membership,key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        if let Some((id, t, p, h, r)) = prior {
            if t != thread || p.as_deref() != previous || h != hash || r != revision {
                return Err(Error::Conflict);
            };
            tx.commit()?;
            return self
                .security_attempt(receipt)?
                .filter(|a| a.id == id)
                .ok_or(Error::Conflict);
        }
        let eligible:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_submission s JOIN fb_classification f ON f.receipt=s.receipt WHERE s.receipt=?1 AND s.channel=?2 AND s.state='accepted' AND s.payload_hash=?3 AND s.config_revision=?4 AND f.security_class='private_security')",params![receipt,channel,hash,revision],|r|r.get(0))?;
        if !eligible {
            return Err(Error::Conflict);
        }
        let active:Option<(String,Option<String>)>=tx.query_row("SELECT attempt_id,human_request FROM fb_security_attempt WHERE receipt=?1 AND active=1",[receipt],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match (active, previous) {
            (None, None) => {}
            (Some((id, Some(req))), Some(p)) if req == p => {
                tx.execute(
                    "UPDATE fb_security_attempt SET active=0 WHERE attempt_id=?1 AND active=1",
                    [id],
                )?;
            }
            _ => return Err(Error::Conflict),
        }
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO fb_security_attempt VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,NULL,1)",
            params![
                id, receipt, channel, requester, membership, key, thread, previous, hash, revision
            ],
        )?;
        tx.commit()?;
        self.security_attempt(receipt)?.ok_or(Error::Conflict)
    }
    pub fn bind_security_request(&mut self, attempt: &str, request: &str) -> Result<()> {
        if !valid(attempt, 256) || !valid(request, 256) {
            return Err(Error::InvalidPath);
        }
        if self.db.execute("UPDATE fb_security_attempt SET human_request=?2 WHERE attempt_id=?1 AND active=1 AND (human_request IS NULL OR human_request=?2)",params![attempt,request])?!=1 {return Err(Error::Conflict)}
        Ok(())
    }
    /// Enumerate only one configured channel. Caller revalidates every effect.
    pub fn product_candidates(
        &self,
        channel: &str,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<ProductCandidate>> {
        if !valid(channel, 256)
            || after.is_some_and(|v| !valid(v, 256))
            || !(1..=100).contains(&limit)
        {
            return Err(Error::InvalidPath);
        }
        let mut q=self.db.prepare("SELECT s.receipt,s.payload_hash FROM fb_submission s JOIN fb_classification f ON f.receipt=s.receipt WHERE s.channel=?1 AND s.receipt>?2 AND ((f.security_class='private_security' AND s.state='accepted') OR (f.security_class='public_feedback' AND s.state='published' AND EXISTS(SELECT 1 FROM fb_inbound i JOIN fb_verified_event e ON e.repo_id=s.repo_id AND e.repo_owner=s.repo_owner AND e.repo_name=s.repo_name AND e.issue_number=s.issue_number AND e.delivery=i.delivery AND e.event_hash=i.event_hash AND e.kind=i.kind WHERE i.receipt=s.receipt))) ORDER BY s.receipt LIMIT ?3")?;
        let rows = q
            .query_map(params![channel, after.unwrap_or(""), limit], |r| {
                Ok(ProductCandidate {
                    receipt: r.get(0)?,
                    payload_hash: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Trusted adapter only. The caller must independently authorize the
    /// source and fixed destination. An inbound row alone is not proof: join
    /// it to the verifier journal on the exact repository, issue and digest.
    pub fn verified_issue_events(
        &self,
        channel: &str,
        receipt: &str,
        limit: u32,
    ) -> Result<Vec<VerifiedIssueEvent>> {
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidPath);
        }
        let mut q = self.db.prepare("SELECT s.receipt,s.repo_id,s.repo_owner,s.repo_name,s.config_revision,s.issue_number,e.delivery,e.event_hash,e.kind,(SELECT action FROM fb_event_action a WHERE a.repo_id=e.repo_id AND a.delivery=e.delivery) FROM fb_submission s JOIN fb_inbound i ON i.receipt=s.receipt JOIN fb_verified_event e ON e.repo_id=s.repo_id AND e.repo_owner=s.repo_owner AND e.repo_name=s.repo_name AND e.issue_number=s.issue_number AND e.delivery=i.delivery AND e.event_hash=i.event_hash AND e.kind=i.kind WHERE s.channel=?1 AND s.receipt=?2 AND s.state='published' ORDER BY e.rowid LIMIT ?3")?;
        let rows = q
            .query_map(params![channel, receipt, limit], |r| {
                Ok(VerifiedIssueEvent {
                    receipt: r.get(0)?,
                    repository_id: r.get(1)?,
                    repository_owner: r.get(2)?,
                    repository_name: r.get(3)?,
                    config_revision: r.get(4)?,
                    issue_number: u64::try_from(r.get::<_, i64>(5)?).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            5,
                            rusqlite::types::Type::Integer,
                            Box::new(e),
                        )
                    })?,
                    delivery: r.get(6)?,
                    event_hash: r.get(7)?,
                    kind: r.get(8)?,
                    action: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Read one exact linked verified delivery without a page-size cutoff.
    pub fn verified_issue_event(
        &self,
        channel: &str,
        receipt: &str,
        delivery: &str,
    ) -> Result<Option<VerifiedIssueEvent>> {
        if !valid(delivery, 256) {
            return Err(Error::InvalidPath);
        }
        self.db.query_row("SELECT s.receipt,s.repo_id,s.repo_owner,s.repo_name,s.config_revision,s.issue_number,e.delivery,e.event_hash,e.kind,(SELECT action FROM fb_event_action a WHERE a.repo_id=e.repo_id AND a.delivery=e.delivery) FROM fb_submission s JOIN fb_inbound i ON i.receipt=s.receipt JOIN fb_verified_event e ON e.repo_id=s.repo_id AND e.repo_owner=s.repo_owner AND e.repo_name=s.repo_name AND e.issue_number=s.issue_number AND e.delivery=i.delivery AND e.event_hash=i.event_hash AND e.kind=i.kind WHERE s.channel=?1 AND s.receipt=?2 AND s.state='published' AND e.delivery=?3", params![channel,receipt,delivery], |r| Ok(VerifiedIssueEvent { receipt:r.get(0)?, repository_id:r.get(1)?, repository_owner:r.get(2)?, repository_name:r.get(3)?, config_revision:r.get(4)?, issue_number:u64::try_from(r.get::<_, i64>(5)?).map_err(|e| rusqlite::Error::FromSqlConversionFailure(5,rusqlite::types::Type::Integer,Box::new(e)))?, delivery:r.get(6)?, event_hash:r.get(7)?, kind:r.get(8)?, action:r.get(9)? })).optional().map_err(Into::into)
    }
    /// Read a unique linked verified event by its cryptographic digest.
    pub fn verified_issue_event_by_hash(
        &self,
        channel: &str,
        receipt: &str,
        event_hash: &[u8],
    ) -> Result<Option<VerifiedIssueEvent>> {
        if event_hash.len() != 32 {
            return Err(Error::InvalidPath);
        }
        self.db.query_row("SELECT s.receipt,s.repo_id,s.repo_owner,s.repo_name,s.config_revision,s.issue_number,e.delivery,e.event_hash,e.kind,(SELECT action FROM fb_event_action a WHERE a.repo_id=e.repo_id AND a.delivery=e.delivery) FROM fb_submission s JOIN fb_inbound i ON i.receipt=s.receipt JOIN fb_verified_event e ON e.repo_id=s.repo_id AND e.repo_owner=s.repo_owner AND e.repo_name=s.repo_name AND e.issue_number=s.issue_number AND e.delivery=i.delivery AND e.event_hash=i.event_hash AND e.kind=i.kind WHERE s.channel=?1 AND s.receipt=?2 AND s.state='published' AND e.event_hash=?3", params![channel,receipt,event_hash], |r| Ok(VerifiedIssueEvent { receipt:r.get(0)?, repository_id:r.get(1)?, repository_owner:r.get(2)?, repository_name:r.get(3)?, config_revision:r.get(4)?, issue_number:u64::try_from(r.get::<_, i64>(5)?).map_err(|e| rusqlite::Error::FromSqlConversionFailure(5,rusqlite::types::Type::Integer,Box::new(e)))?, delivery:r.get(6)?, event_hash:r.get(7)?, kind:r.get(8)?, action:r.get(9)? })).optional().map_err(Into::into)
    }
    /// Called only after a complete reviewer-scoped payload read is authorized.
    pub fn record_review_view(
        &mut self,
        id: &str,
        request: &str,
        principal: &str,
        membership: &str,
        hash: &[u8],
    ) -> Result<()> {
        if !valid(request, 256)
            || !valid(principal, 256)
            || !valid(membership, 256)
            || hash.len() != 32
        {
            return Err(Error::InvalidPath);
        }
        if self.db.execute("INSERT OR IGNORE INTO fb_review_views SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM fb_submission WHERE receipt=?1 AND payload_hash=?5)",params![id,request,principal,membership,hash])? != 1 {
            let found:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM fb_review_views WHERE receipt=?1 AND request_id=?2 AND principal=?3 AND membership=?4 AND payload_hash=?5)",params![id,request,principal,membership,hash],|r|r.get(0))?; if !found{return Err(Error::Conflict)}
        }
        Ok(())
    }
    pub fn review_viewed(
        &self,
        id: &str,
        request: &str,
        principal: &str,
        membership: &str,
        hash: &[u8],
    ) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM fb_review_views WHERE receipt=?1 AND request_id=?2 AND principal=?3 AND membership=?4 AND payload_hash=?5)",params![id,request,principal,membership,hash],|r|r.get(0))?)
    }
    /// Bounded scan of published decisions awaiting an authoritative ACK.
    pub fn approval_ack_candidates(&mut self, limit: u32) -> Result<Vec<Candidate>> {
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cursor: i64 = tx.query_row("SELECT ack_cursor FROM fb_meta", [], |r| r.get(0))?;
        fn read(
            tx: &rusqlite::Transaction<'_>,
            cursor: i64,
            limit: u32,
        ) -> Result<Vec<(i64, Candidate)>> {
            let mut q=tx.prepare("SELECT rowid,receipt,channel,actor_kind,actor_id,owner,membership,source_thread,payload_hash,repo_owner,repo_name,config_revision,review_required,review_thread,repo_id FROM fb_submission WHERE rowid>?1 AND state IN ('published','rejected') AND approval_state='pending' ORDER BY rowid LIMIT ?2")?;
            let rows = q
                .query_map(params![cursor, limit], |r| {
                    Ok((
                        r.get(0)?,
                        Candidate {
                            receipt: r.get(1)?,
                            channel: r.get(2)?,
                            actor: Actor {
                                kind: r.get(3)?,
                                id: r.get(4)?,
                                owner: r.get(5)?,
                                membership: r.get(6)?,
                            },
                            source_thread: r.get(7)?,
                            review_thread: r.get(13)?,
                            payload_hash: r.get(8)?,
                            target: Target {
                                owner: r.get(9)?,
                                repo: r.get(10)?,
                                revision: r.get(11)?,
                                review_required: r.get(12)?,
                                repository_id: r.get(14)?,
                            },
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        }
        let mut rows = read(&tx, cursor, limit)?;
        if rows.is_empty() && cursor != 0 {
            rows = read(&tx, 0, limit)?;
        }
        tx.execute(
            "UPDATE fb_meta SET ack_cursor=?1",
            [rows.last().map(|r| r.0).unwrap_or(0)],
        )?;
        tx.commit()?;
        Ok(rows.into_iter().map(|(_, v)| v).collect())
    }
    pub fn approval_acknowledged(&mut self, id: &str) -> Result<()> {
        if self.db.execute("UPDATE fb_submission SET approval_state='acknowledged' WHERE receipt=?1 AND state IN ('published','rejected') AND approval_state='pending'",[id])? != 1 {return Err(Error::Conflict)}
        Ok(())
    }
    /// Lookup only the same authenticated membership's idempotency key.
    pub fn request(
        &self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        key: &str,
    ) -> Result<Receipt> {
        let id: Option<String> = self.db.query_row("SELECT receipt FROM fb_submission WHERE channel=?1 AND actor_kind=?2 AND actor_id=?3 AND owner=?4 AND membership=?5 AND request_key=?6", params![channel,actor.kind,actor.id,actor.owner,actor.membership,key], |r| r.get(0)).optional()?;
        self.get(authority, actor, channel, &id.ok_or(Error::NotFound)?)
    }
    /// A human rejection is terminal and never reaches the external publisher.
    pub fn reject(
        &mut self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
        target: &Target,
    ) -> Result<()> {
        self.get(authority, actor, channel, id)?;
        if !target.review_required {
            return Err(Error::Conflict);
        }
        if self.db.execute("UPDATE fb_submission SET state='rejected',approval_state='pending' WHERE receipt=?1 AND channel=?2 AND state='accepted' AND repo_owner=?3 AND repo_name=?4 AND config_revision=?5 AND review_required=1 AND repo_id=?6",params![id,channel,target.owner,target.repo,target.revision,target.repository_id])? != 1 {return Err(Error::Conflict)}
        Ok(())
    }
    /// Persist the irreversible boundary before the host calls GitHub. Never
    /// call this again after external_start, including after a process crash.
    pub fn begin(
        &mut self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
        current_target: &Target,
    ) -> Result<Publication> {
        self.get(authority, actor, channel, id)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row:Option<(String,String,String,String,String,String,bool,i64)>=tx.query_row("SELECT title,body,repo_owner,repo_name,config_revision,state,review_required,repo_id FROM fb_submission WHERE receipt=?1 AND channel=?2 AND EXISTS(SELECT 1 FROM fb_classification f WHERE f.receipt=fb_submission.receipt AND f.security_class='public_feedback') AND NOT EXISTS(SELECT 1 FROM fb_submission private JOIN fb_classification pc ON pc.receipt=private.receipt WHERE private.channel=fb_submission.channel AND private.actor_kind=fb_submission.actor_kind AND private.actor_id=fb_submission.actor_id AND private.membership=fb_submission.membership AND private.title=fb_submission.title AND private.body=fb_submission.body AND pc.security_class='private_security') ",params![id,channel],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let (title, body, owner, repo, revision, state, review_required, repository_id) =
            row.ok_or(Error::NotFound)?;
        if state != "accepted"
            || review_required != current_target.review_required
            || repository_id != current_target.repository_id
            || (&owner, &repo, &revision)
                != (
                    &current_target.owner,
                    &current_target.repo,
                    &current_target.revision,
                )
        {
            return Err(Error::Conflict);
        }
        if tx.execute(
            "UPDATE fb_submission SET state='external_start' WHERE receipt=?1 AND state='accepted'",
            [id],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(Publication {
            receipt: id.into(),
            title,
            body,
            target: current_target.clone(),
        })
    }
    pub fn begin_security(
        &mut self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
        current_target: &Target,
        request_id: &str,
        decision_id: &str,
    ) -> Result<Publication> {
        self.get(authority, actor, channel, id)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row:Option<(String,String,String,String,String,String,bool,i64)>=tx.query_row("SELECT title,body,repo_owner,repo_name,config_revision,state,review_required,repo_id FROM fb_submission WHERE receipt=?1 AND channel=?2 AND EXISTS(SELECT 1 FROM fb_classification f WHERE f.receipt=fb_submission.receipt AND f.security_class='private_security') ",params![id,channel],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let (title, body, owner, repo, revision, state, review_required, repository_id) =
            row.ok_or(Error::NotFound)?;
        // HumanRequest lives in collaboration.sqlite3. The trusted caller
        // checks its exact decision and current principals immediately before
        // and after this transaction; this DB can atomically fence the view/hash.
        if !valid(request_id, 256) || !valid(decision_id, 256) {
            return Err(Error::InvalidPath);
        }
        let authorized:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_review_views WHERE receipt=?1 AND request_id=?2 AND payload_hash=(SELECT payload_hash FROM fb_submission WHERE receipt=?1))",params![id,request_id],|r|r.get(0))?;
        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_security_attempt a JOIN fb_submission s ON s.receipt=a.receipt WHERE a.receipt=?1 AND a.channel=?2 AND a.active=1 AND a.human_request=?3 AND a.payload_hash=s.payload_hash AND a.config_revision=s.config_revision)",params![id,channel,request_id],|r|r.get(0))?;
        if !authorized || !active {
            return Err(Error::Conflict);
        }
        if state != "accepted"
            || review_required != current_target.review_required
            || repository_id != current_target.repository_id
            || (&owner, &repo, &revision)
                != (
                    &current_target.owner,
                    &current_target.repo,
                    &current_target.revision,
                )
        {
            return Err(Error::Conflict);
        }
        if tx.execute(
            "UPDATE fb_submission SET state='external_start' WHERE receipt=?1 AND state='accepted'",
            [id],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(Publication {
            receipt: id.into(),
            title,
            body,
            target: current_target.clone(),
        })
    }
    /// A timeout, transport error, ambiguous response or process restart is
    /// uncertain. Receipt can be resolved only by a verified exact marker match.
    pub fn uncertain(&mut self, id: &str) -> Result<()> {
        if self.db.execute("UPDATE fb_submission SET state='uncertain' WHERE receipt=?1 AND state='external_start'",[id])? != 1 { return Err(Error::Conflict); }
        Ok(())
    }
    pub fn recover_interrupted(&mut self) -> Result<usize> {
        Ok(self.db.execute(
            "UPDATE fb_submission SET state='uncertain' WHERE state='external_start'",
            [],
        )?)
    }
    pub fn published(
        &mut self,
        id: &str,
        target: &Target,
        number: u64,
        url: &str,
        node_id: &str,
        approval_required: bool,
    ) -> Result<()> {
        if number == 0
            || number > i64::MAX as u64
            || url
                != format!(
                    "https://github.com/{}/{}/issues/{}",
                    target.owner, target.repo, number
                )
            || !valid(url, 2048)
            || !valid(node_id, 512)
        {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expected_approval: bool = tx.query_row("SELECT review_required OR EXISTS(SELECT 1 FROM fb_classification f WHERE f.receipt=fb_submission.receipt AND f.security_class='private_security') FROM fb_submission WHERE receipt=?1",[id],|r|r.get(0)).optional()?.ok_or(Error::NotFound)?;
        if expected_approval != approval_required {
            return Err(Error::Conflict);
        }
        if tx.execute("UPDATE fb_submission SET state='published',issue_number=?2,issue_url=?3,issue_node_id=?7,approval_state=?8 WHERE receipt=?1 AND repo_owner=?4 AND repo_name=?5 AND config_revision=?6 AND review_required=?9 AND repo_id=?10 AND state IN ('external_start','uncertain')",params![id,number as i64,url,target.owner,target.repo,target.revision,node_id,if approval_required {"pending"} else {"none"},target.review_required,target.repository_id])? != 1 {return Err(Error::Conflict)}
        tx.execute("INSERT OR IGNORE INTO fb_inbound SELECT ?1,delivery,event_hash,kind FROM fb_verified_event WHERE repo_owner=?2 AND repo_name=?3 AND issue_number=?4 AND repo_id=?5",params![id,target.owner,target.repo,number as i64,target.repository_id])?;
        tx.execute("INSERT OR IGNORE INTO fb_return SELECT ?1,delivery,'pending' FROM fb_verified_event WHERE repo_owner=?2 AND repo_name=?3 AND issue_number=?4 AND repo_id=?5 AND EXISTS(SELECT 1 FROM fb_submission WHERE receipt=?1 AND return_to_thread=1)",params![id,target.owner,target.repo,number as i64,target.repository_id])?;
        tx.commit()?;
        Ok(())
    }
    /// Persist a verified event even if GitHub delivers it before the POST
    /// receipt is recorded. A different payload under the same delivery conflicts.
    pub fn store_verified_event(
        &mut self,
        owner: &str,
        repo: &str,
        repository_id: i64,
        number: u64,
        delivery: &str,
        hash: &[u8],
        kind: &str,
        action: &str,
    ) -> Result<()> {
        if !matches!(
            action,
            "opened" | "reopened" | "closed" | "edited" | "unknown"
        ) || !valid(owner, 100)
            || !valid(repo, 100)
            || repository_id <= 0
            || number == 0
            || number > i64::MAX as u64
            || !valid(delivery, 256)
            || hash.len() != 32
            || !matches!(kind, "issue" | "pull_request")
        {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior:Option<(i64,Vec<u8>,String,String,String,String)>=tx.query_row("SELECT issue_number,event_hash,kind,repo_owner,repo_name,(SELECT action FROM fb_event_action a WHERE a.repo_id=fb_verified_event.repo_id AND a.delivery=fb_verified_event.delivery) FROM fb_verified_event WHERE repo_id=?1 AND delivery=?2",params![repository_id,delivery],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        if let Some((old_number, old_hash, old_kind, old_owner, old_repo, old_action)) = prior {
            if old_number != number as i64
                || old_hash != hash
                || old_kind != kind
                || old_action != action
                || old_owner != owner
                || old_repo != repo
            {
                return Err(Error::Conflict);
            };
            return Ok(());
        }
        let duplicate: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM fb_verified_event WHERE repo_id=?1 AND event_hash=?2)",
            params![repository_id, hash],
            |r| r.get(0),
        )?;
        if duplicate {
            return Ok(());
        }
        tx.execute(
            "INSERT INTO fb_verified_event(repo_owner,repo_name,repo_id,issue_number,delivery,event_hash,kind) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![owner, repo, repository_id, number as i64, delivery, hash, kind],
        )?;
        tx.execute(
            "INSERT INTO fb_event_action VALUES(?1,?2,?3)",
            params![repository_id, delivery, action],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Advance at most `limit` receipt links for the oldest verified event.
    /// Progress survives restart; publications committed later independently
    /// reconcile all already-recorded events in the publication transaction.
    pub fn link_verified_event(&mut self, limit: u32) -> Result<bool> {
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let event:Option<(String,String,i64,i64,String,Vec<u8>,String,String)>=tx.query_row("SELECT repo_owner,repo_name,repo_id,issue_number,delivery,event_hash,kind,link_cursor FROM fb_verified_event WHERE link_state='pending' ORDER BY rowid LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).optional()?;
        let Some((owner, repo, repository_id, number, delivery, hash, kind, cursor)) = event else {
            return Ok(false);
        };
        let ids = {
            let mut q=tx.prepare("SELECT receipt FROM fb_submission WHERE state='published' AND repo_owner=?1 AND repo_name=?2 AND issue_number=?3 AND repo_id=?6 AND receipt>?4 ORDER BY receipt LIMIT ?5")?;
            let rows = q
                .query_map(
                    params![owner, repo, number, cursor, limit, repository_id],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for id in &ids {
            tx.execute(
                "INSERT OR IGNORE INTO fb_inbound VALUES(?1,?2,?3,?4)",
                params![id, delivery, hash, kind],
            )?;
            tx.execute("INSERT OR IGNORE INTO fb_return SELECT ?1,?2,'pending' WHERE EXISTS(SELECT 1 FROM fb_submission WHERE receipt=?1 AND return_to_thread=1)",params![id,delivery])?;
        }
        let next = ids.last().cloned().unwrap_or(cursor);
        let state = if ids.len() < limit as usize {
            "linked"
        } else {
            "pending"
        };
        tx.execute("UPDATE fb_verified_event SET link_cursor=?4,link_state=?5 WHERE repo_owner=?1 AND repo_name=?2 AND delivery=?3 AND repo_id=?6",params![owner,repo,delivery,next,state,repository_id])?;
        tx.commit()?;
        Ok(true)
    }
    /// Lookup references only after the host has verified a webhook signature
    /// against an allowed subscription and its fixed repository. The cursor
    /// bounds work when multiple submissions refer to the same issue.
    pub fn matching_issue(
        &self,
        owner: &str,
        repo: &str,
        repository_id: i64,
        number: u64,
        after: &str,
        limit: u32,
    ) -> Result<Vec<(String, Target)>> {
        if !valid(owner, 100)
            || !valid(repo, 100)
            || repository_id <= 0
            || number == 0
            || number > i64::MAX as u64
            || after.len() > 256
            || !(1..=100).contains(&limit)
        {
            return Err(Error::InvalidPath);
        }
        let mut q=self.db.prepare("SELECT receipt,config_revision,review_required,repo_id FROM fb_submission WHERE state='published' AND repo_owner=?1 AND repo_name=?2 AND issue_number=?3 AND repo_id=?6 AND receipt>?4 ORDER BY receipt LIMIT ?5")?;
        let rows = q
            .query_map(
                params![owner, repo, number as i64, after, limit, repository_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        Target {
                            owner: owner.into(),
                            repo: repo.into(),
                            revision: r.get(1)?,
                            review_required: r.get(2)?,
                            repository_id: r.get(3)?,
                        },
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Deduplicate a verified inbound event, enqueue a private source return, and
    /// never create a new publication from an issue webhook.
    pub fn inbound(
        &mut self,
        id: &str,
        target: &Target,
        issue_number: u64,
        delivery: &str,
        event_hash: &[u8],
        kind: &str,
    ) -> Result<()> {
        if !valid(delivery, 256)
            || event_hash.len() != 32
            || !matches!(kind, "issue" | "pull_request")
        {
            return Err(Error::InvalidPath);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM fb_submission WHERE receipt=?1 AND state='published' AND repo_owner=?2 AND repo_name=?3 AND config_revision=?4 AND issue_number=?5 AND review_required=?6 AND repo_id=?7)",params![id,target.owner,target.repo,target.revision,issue_number as i64,target.review_required,target.repository_id],|r|r.get(0))?;
        if !found {
            return Err(Error::NotFound);
        }
        let old: Option<(Vec<u8>, String)> = tx
            .query_row(
                "SELECT event_hash,kind FROM fb_inbound WHERE receipt=?1 AND delivery=?2",
                params![id, delivery],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((hash, k)) = old {
            if hash != event_hash || k != kind {
                return Err(Error::Conflict);
            }
            return Ok(());
        }
        tx.execute(
            "INSERT INTO fb_inbound VALUES(?1,?2,?3,?4)",
            params![id, delivery, event_hash, kind],
        )?;
        tx.execute(
            "INSERT INTO fb_return SELECT ?1,?2,'pending' WHERE EXISTS(SELECT 1 FROM fb_submission WHERE receipt=?1 AND return_to_thread=1)",
            params![id, delivery],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Return notifications to the original authorized source only. The host
    /// must deliver to the real Thread/requester and acknowledge afterward.
    pub fn pending_returns(
        &self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
    ) -> Result<Vec<String>> {
        self.get(authority, actor, channel, id)?;
        let mut q = self.db.prepare(
            "SELECT delivery FROM fb_return WHERE receipt=?1 AND state='pending' ORDER BY rowid",
        )?;
        let rows = q
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn ack_return(
        &mut self,
        authority: &impl Authority,
        actor: &Actor,
        channel: &str,
        id: &str,
        delivery: &str,
    ) -> Result<()> {
        self.get(authority, actor, channel, id)?;
        if self.db.execute("UPDATE fb_return SET state='delivered' WHERE receipt=?1 AND delivery=?2 AND state='pending'", params![id,delivery])? != 1 { return Err(Error::Conflict); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TenantCatalog, TenantId};
    struct Access(bool);
    impl Authority for Access {
        fn allowed(&self, _: &str, _: &Actor, _: &str, _: Option<&str>) -> bool {
            self.0
        }
    }
    fn fixture() -> (TenantRuntime, Actor, Target, Submission) {
        let path = std::env::temp_dir().join(format!("pharos-feedback-test-{}", Uuid::new_v4()));
        let cat = TenantCatalog::initialize(path).unwrap();
        let rt = cat
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        (
            rt,
            Actor {
                kind: "user".into(),
                id: "alice".into(),
                owner: "alice".into(),
                membership: "member-1".into(),
            },
            Target {
                owner: "pai".into(),
                repo: "pharos".into(),
                repository_id: 1,
                revision: "1".into(),
                review_required: false,
            },
            Submission {
                security_class: SecurityClass::PublicFeedback,
                title: "Bug".into(),
                body: "Steps".into(),
                source_thread: Some("thread".into()),
                review_thread: None,
                return_to_thread: false,
            },
        )
    }
    #[test]
    fn idempotent_and_foreign_or_revoked_denied() {
        let (rt, actor, target, input) = fixture();
        let mut ledger = Ledger::initialize(&rt).unwrap();
        let first = ledger
            .submit(&Access(true), &actor, "channel", &target, "key", &input)
            .unwrap();
        assert_eq!(
            first,
            ledger
                .submit(&Access(true), &actor, "channel", &target, "key", &input)
                .unwrap()
        );
        let preview = ledger.review_payload("channel", &first.id).unwrap();
        ledger
            .record_review_view(
                &first.id,
                "hr",
                "reviewer",
                "review-member",
                &preview.payload_hash,
            )
            .unwrap();
        assert!(
            ledger
                .review_viewed(
                    &first.id,
                    "hr",
                    "reviewer",
                    "review-member",
                    &preview.payload_hash
                )
                .unwrap()
        );
        assert!(
            !ledger
                .review_viewed(
                    &first.id,
                    "hr",
                    "reviewer",
                    "other-member",
                    &preview.payload_hash
                )
                .unwrap()
        );
        assert!(
            ledger
                .record_review_view(&first.id, "hr", "reviewer", "review-member", &[8; 32])
                .is_err()
        );
        let mut consent_changed = input.clone();
        consent_changed.return_to_thread = true;
        assert!(matches!(
            ledger.submit(
                &Access(true),
                &actor,
                "channel",
                &target,
                "key",
                &consent_changed
            ),
            Err(Error::Conflict)
        ));
        let mut changed = input.clone();
        changed.body = "different".into();
        assert!(matches!(
            ledger.submit(&Access(true), &actor, "channel", &target, "key", &changed),
            Err(Error::Conflict)
        ));
        let mut other = actor.clone();
        other.id = "bob".into();
        assert!(matches!(
            ledger.get(&Access(true), &other, "channel", &first.id),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            ledger.get(&Access(false), &actor, "channel", &first.id),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            ledger.begin(&Access(false), &actor, "channel", &first.id, &target),
            Err(Error::NotFound)
        ));
    }
    #[test]
    fn interrupted_publication_never_starts_twice_and_inbound_deduplicates() {
        let (rt, actor, target, input) = fixture();
        let mut ledger = Ledger::initialize(&rt).unwrap();
        let r = ledger
            .submit(&Access(true), &actor, "channel", &target, "key", &input)
            .unwrap();
        ledger
            .begin(&Access(true), &actor, "channel", &r.id, &target)
            .unwrap();
        drop(ledger);
        let mut ledger = Ledger::open(&rt).unwrap();
        assert_eq!(ledger.recover_interrupted().unwrap(), 1);
        assert!(matches!(
            ledger.begin(&Access(true), &actor, "channel", &r.id, &target),
            Err(Error::Conflict)
        ));
        assert_eq!(
            ledger
                .get(&Access(true), &actor, "channel", &r.id)
                .unwrap()
                .state,
            "uncertain"
        );
        assert!(
            ledger
                .published(
                    &r.id,
                    &target,
                    4,
                    "https://github.com/other/repo/issues/4",
                    "node",
                    false
                )
                .is_err()
        );
        ledger
            .published(
                &r.id,
                &target,
                4,
                "https://github.com/pai/pharos/issues/4",
                "node",
                false,
            )
            .unwrap();
        ledger
            .inbound(&r.id, &target, 4, "delivery", &[1; 32], "issue")
            .unwrap();
        ledger
            .inbound(&r.id, &target, 4, "delivery", &[1; 32], "issue")
            .unwrap();
        assert!(matches!(
            ledger.inbound(&r.id, &target, 4, "delivery", &[2; 32], "issue"),
            Err(Error::Conflict)
        ));
        assert!(
            ledger
                .pending_returns(&Access(true), &actor, "channel", &r.id)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            ledger.inbound(&r.id, &target, 5, "other", &[1; 32], "issue"),
            Err(Error::NotFound)
        ));
    }
    #[test]
    fn foreign_tenant_does_not_observe_other_receipts() {
        let path = std::env::temp_dir().join(format!("pharos-feedback-foreign-{}", Uuid::new_v4()));
        let cat = TenantCatalog::initialize(path).unwrap();
        let a = cat
            .bootstrap(&TenantId::parse("tenant-a").unwrap())
            .unwrap();
        let b = cat
            .bootstrap(&TenantId::parse("tenant-b").unwrap())
            .unwrap();
        let mut first = Ledger::initialize(&a).unwrap();
        let second = Ledger::initialize(&b).unwrap();
        let actor = Actor {
            kind: "user".into(),
            id: "same".into(),
            owner: "same".into(),
            membership: "member".into(),
        };
        let target = Target {
            owner: "pai".into(),
            repo: "pharos".into(),
            repository_id: 1,
            revision: "1".into(),
            review_required: false,
        };
        let input = Submission {
            security_class: SecurityClass::PublicFeedback,
            title: "Title".into(),
            body: "Body".into(),
            source_thread: None,
            review_thread: None,
            return_to_thread: false,
        };
        let receipt = first
            .submit(&Access(true), &actor, "channel", &target, "key", &input)
            .unwrap();
        assert!(matches!(
            second.get(&Access(true), &actor, "channel", &receipt.id),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            second.request(&Access(true), &actor, "channel", "key"),
            Err(Error::NotFound)
        ));
    }
    #[test]
    fn verified_webhook_before_receipt_is_not_lost_and_never_republishes() {
        let (rt, actor, target, mut input) = fixture();
        input.return_to_thread = true;
        let mut ledger = Ledger::initialize(&rt).unwrap();
        let receipt = ledger
            .submit(&Access(true), &actor, "channel", &target, "key", &input)
            .unwrap();
        ledger
            .begin(&Access(true), &actor, "channel", &receipt.id, &target)
            .unwrap();
        ledger
            .store_verified_event(
                "pai", "pharos", 1, 4, "delivery", &[1; 32], "issue", "opened",
            )
            .unwrap();
        ledger
            .store_verified_event(
                "pai", "pharos", 1, 4, "delivery", &[1; 32], "issue", "opened",
            )
            .unwrap();
        ledger
            .store_verified_event(
                "pai",
                "pharos",
                1,
                4,
                "replay-other-id",
                &[1; 32],
                "issue",
                "opened",
            )
            .unwrap();
        assert!(matches!(
            ledger.store_verified_event(
                "pai", "pharos", 1, 4, "delivery", &[2; 32], "issue", "opened"
            ),
            Err(Error::Conflict)
        ));
        ledger
            .published(
                &receipt.id,
                &target,
                4,
                "https://github.com/pai/pharos/issues/4",
                "node",
                false,
            )
            .unwrap();
        assert_eq!(
            ledger
                .pending_returns(&Access(true), &actor, "channel", &receipt.id)
                .unwrap(),
            vec!["delivery"]
        );
        assert!(matches!(
            ledger.begin(&Access(true), &actor, "channel", &receipt.id, &target),
            Err(Error::Conflict)
        ));
    }
    #[test]
    fn webhook_link_cursor_recovers_across_reopen_with_small_pages() {
        let (rt, actor, target, mut input) = fixture();
        input.return_to_thread = true;
        let mut ledger = Ledger::initialize(&rt).unwrap();
        let first = ledger
            .submit(&Access(true), &actor, "channel", &target, "first", &input)
            .unwrap();
        let second = ledger
            .submit(&Access(true), &actor, "channel", &target, "second", &input)
            .unwrap();
        for id in [&first.id, &second.id] {
            ledger
                .begin(&Access(true), &actor, "channel", id, &target)
                .unwrap();
            ledger
                .published(
                    id,
                    &target,
                    4,
                    "https://github.com/pai/pharos/issues/4",
                    "node",
                    false,
                )
                .unwrap();
        }
        ledger
            .store_verified_event(
                "pai", "pharos", 1, 4, "delivery", &[1; 32], "issue", "opened",
            )
            .unwrap();
        assert!(ledger.link_verified_event(1).unwrap());
        drop(ledger);
        let mut ledger = Ledger::open(&rt).unwrap();
        assert!(ledger.link_verified_event(1).unwrap());
        assert!(ledger.link_verified_event(1).unwrap());
        assert!(!ledger.link_verified_event(1).unwrap());
        for id in [&first.id, &second.id] {
            assert_eq!(
                ledger
                    .pending_returns(&Access(true), &actor, "channel", id)
                    .unwrap(),
                vec!["delivery"]
            );
        }
    }
}
