//! Explicitly provisioned tenant metadata directory; authorization is the caller's obligation.
use crate::{Error, Result, TenantRuntime};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

const SCHEMA: &str = "CREATE TABLE dir_meta(version INTEGER NOT NULL);\
CREATE TABLE dir_node(node_id TEXT PRIMARY KEY, owner TEXT NOT NULL, membership TEXT NOT NULL, display_name TEXT NOT NULL, last_seen INTEGER NOT NULL);\
CREATE TABLE dir_session(node_id TEXT NOT NULL, session_ref TEXT NOT NULL, owner TEXT NOT NULL, membership TEXT NOT NULL, name TEXT NOT NULL, provider TEXT, project TEXT, PRIMARY KEY(node_id,session_ref));\
CREATE TABLE dir_channel(node_id TEXT NOT NULL, session_ref TEXT NOT NULL, channel_id TEXT NOT NULL, PRIMARY KEY(node_id,session_ref,channel_id));";
#[derive(Clone, Debug)]
pub struct Presentation {
    pub owner: String,
    pub membership: String,
    pub display_name: String,
    pub last_seen: i64,
}
#[derive(Clone, Debug)]
pub struct PublishedSession {
    pub node_id: String,
    pub session_ref: String,
    pub owner: String,
    pub membership: String,
    pub name: String,
    pub provider: Option<String>,
    pub project: Option<String>,
    pub channels: Vec<String>,
}
pub struct Directory {
    db: Connection,
}
fn schema(db: &Connection) -> Result<Vec<(String, String, String, Option<String>)>> {
    let mut q=db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE substr(name,1,4)='dir_' OR substr(tbl_name,1,4)='dir_' ORDER BY type,name")?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
impl Directory {
    pub fn initialize(runtime: &TenantRuntime) -> Result<Self> {
        let mut db = runtime.open_database()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !schema(&tx)?.is_empty() {
            return Err(Error::UnsupportedDatabase);
        }
        tx.execute_batch(SCHEMA)?;
        tx.execute("INSERT INTO dir_meta VALUES(1)", [])?;
        tx.commit()?;
        Self::open(runtime)
    }
    pub fn open(runtime: &TenantRuntime) -> Result<Self> {
        let db = runtime.open_database()?;
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(SCHEMA)?;
        if schema(&db)? != schema(&expected)? {
            return Err(Error::UnsupportedDatabase);
        }
        let versions = {
            let mut q = db.prepare("SELECT version FROM dir_meta")?;
            let v = q
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        if versions != [1] {
            return Err(Error::UnsupportedDatabase);
        }
        Ok(Self { db })
    }
    pub fn presence(&self, node: &str) -> Result<Option<Presentation>> {
        Ok(self
            .db
            .query_row(
                "SELECT owner,membership,display_name,last_seen FROM dir_node WHERE node_id=?1",
                [node],
                |r| {
                    Ok(Presentation {
                        owner: r.get(0)?,
                        membership: r.get(1)?,
                        display_name: r.get(2)?,
                        last_seen: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }
    pub fn heartbeat(
        &self,
        node: &str,
        owner: &str,
        membership: &str,
        name: &str,
        time: i64,
    ) -> Result<()> {
        self.db.execute("INSERT INTO dir_node VALUES(?1,?2,?3,?4,?5) ON CONFLICT(node_id) DO UPDATE SET owner=excluded.owner,membership=excluded.membership,display_name=excluded.display_name,last_seen=excluded.last_seen",params![node,owner,membership,name,time])?;
        Ok(())
    }
    pub fn upsert(&mut self, s: &PublishedSession) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO dir_session VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(node_id,session_ref) DO UPDATE SET owner=excluded.owner,membership=excluded.membership,name=excluded.name,provider=excluded.provider,project=excluded.project",params![s.node_id,s.session_ref,s.owner,s.membership,s.name,s.provider,s.project])?;
        tx.execute(
            "DELETE FROM dir_channel WHERE node_id=?1 AND session_ref=?2",
            params![s.node_id, s.session_ref],
        )?;
        for channel in &s.channels {
            tx.execute(
                "INSERT INTO dir_channel VALUES(?1,?2,?3)",
                params![s.node_id, s.session_ref, channel],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn remove(
        &mut self,
        node: &str,
        session: &str,
        owner: &str,
        membership: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM dir_channel WHERE node_id=?1 AND session_ref=?2 AND EXISTS(SELECT 1 FROM dir_session WHERE node_id=?1 AND session_ref=?2 AND owner=?3 AND membership=?4)",params![node,session,owner,membership])?;
        tx.execute("DELETE FROM dir_session WHERE node_id=?1 AND session_ref=?2 AND owner=?3 AND membership=?4",params![node,session,owner,membership])?;
        tx.commit()?;
        Ok(())
    }
    pub fn sessions(&self) -> Result<Vec<PublishedSession>> {
        let mut q=self.db.prepare("SELECT node_id,session_ref,owner,membership,name,provider,project FROM dir_session ORDER BY node_id,session_ref")?;
        let rows = q
            .query_map([], |r| {
                Ok(PublishedSession {
                    node_id: r.get(0)?,
                    session_ref: r.get(1)?,
                    owner: r.get(2)?,
                    membership: r.get(3)?,
                    name: r.get(4)?,
                    provider: r.get(5)?,
                    project: r.get(6)?,
                    channels: vec![],
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for mut s in rows {
            let mut q=self.db.prepare("SELECT channel_id FROM dir_channel WHERE node_id=?1 AND session_ref=?2 ORDER BY channel_id")?;
            s.channels = q
                .query_map(params![s.node_id, s.session_ref], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(s);
        }
        Ok(out)
    }
}
