//! Persistent round-robin scheduling of durable guest discovery delivery.
use crate::guest_channel::GuestDiscoveryEvent;
use crate::{ChatError, SqliteChatStore};
use rusqlite::{TransactionBehavior, params};
use sha2::{Digest, Sha256};
type Result<T> = std::result::Result<T, ChatError>;
pub const SCHEMA: &str = r#"
CREATE TABLE guest_discovery_fair_clock (singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton=1),clock INTEGER NOT NULL CHECK(clock>=0)) STRICT;
INSERT INTO guest_discovery_fair_clock VALUES(1,0);
CREATE TABLE guest_discovery_fair_partitions (partition_id TEXT PRIMARY KEY NOT NULL,last_claim INTEGER NOT NULL CHECK(last_claim>=0)) STRICT;
CREATE TABLE guest_discovery_fair_events (event_id TEXT PRIMARY KEY NOT NULL REFERENCES guest_discovery_outbox(event_id),partition_id TEXT NOT NULL REFERENCES guest_discovery_fair_partitions(partition_id)) STRICT;
"#;
/// Called inside the same transaction that inserts the durable A outbox record.
pub(crate) fn register_event(
    c: &rusqlite::Connection,
    event_id: &str,
    home: &str,
    channel: &str,
    kind: &str,
    principal: &str,
    membership: &str,
    agent: Option<&str>,
) -> Result<()> {
    let _: i64 = c.query_row(
        "SELECT clock FROM guest_discovery_fair_clock WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let fields = serde_json::json!([home, channel, kind, principal, membership, agent]);
    let partition = format!("{:x}", Sha256::digest(fields.to_string().as_bytes()));
    c.execute("INSERT OR IGNORE INTO guest_discovery_fair_partitions(partition_id,last_claim) SELECT ?1,clock FROM guest_discovery_fair_clock WHERE singleton=1",[&partition])?;
    c.execute(
        "INSERT INTO guest_discovery_fair_events(event_id,partition_id) VALUES(?1,?2)",
        params![event_id, partition],
    )?;
    Ok(())
}
impl SqliteChatStore {
    /// Claim at most one oldest pending event per recipient/channel per pass.
    /// Advancing the durable scheduling clock is not an ACK; only B's durable commit can ACK.
    pub fn guest_discovery_claim(&self, limit: u32) -> Result<Vec<GuestDiscoveryEvent>> {
        if !(1..=100).contains(&limit) {
            return Err(ChatError::InvalidRequest("discovery claim limit".into()));
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _: i64 = tx.query_row(
            "SELECT clock FROM guest_discovery_fair_clock WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        let partitions: Vec<(String, i64)> = {
            let mut q=tx.prepare("SELECT f.partition_id,MIN(o.sequence) FROM guest_discovery_fair_partitions f JOIN guest_discovery_fair_events e ON e.partition_id=f.partition_id JOIN guest_discovery_outbox o ON o.event_id=e.event_id WHERE o.acknowledged=0 GROUP BY f.partition_id,f.last_claim ORDER BY f.last_claim,f.partition_id LIMIT ?1")?;
            let rows = q.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut result = Vec::with_capacity(partitions.len());
        for (partition, sequence) in partitions {
            let event=tx.query_row("SELECT sequence,event_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload FROM guest_discovery_outbox WHERE sequence=?1 AND acknowledged=0",[sequence],|r|Ok(GuestDiscoveryEvent{sequence:r.get(0)?,event_id:r.get(1)?,host_tenant_id:r.get(2)?,home_tenant_id:r.get(3)?,subject_kind:r.get(4)?,invite_id:r.get(5)?,revision:r.get(6)?,kind:r.get(7)?,payload:r.get(8)?}))?;
            tx.execute(
                "UPDATE guest_discovery_fair_clock SET clock=clock+1 WHERE singleton=1",
                [],
            )?;
            tx.execute("UPDATE guest_discovery_fair_partitions SET last_claim=(SELECT clock FROM guest_discovery_fair_clock WHERE singleton=1) WHERE partition_id=?1",[partition])?;
            result.push(event);
        }
        tx.commit()?;
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unacknowledged_partitions_rotate_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = SqliteChatStore::initialize_tenant(&path, "host-a").unwrap();
        {
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            for i in 0..3 {
                let id = format!("event-{i}");
                let invite = format!("invite-{i}");
                let principal = format!("user-{i}");
                tx.execute("INSERT INTO guest_discovery_outbox(event_id,host_tenant_id,home_tenant_id,subject_kind,invite_id,revision,kind,payload) VALUES(?1,'host-a','home-b','human',?2,1,'invited','{}')",params![id,invite]).unwrap();
                register_event(
                    &tx,
                    &id,
                    "home-b",
                    "channel",
                    "human",
                    &principal,
                    "membership",
                    None,
                )
                .unwrap()
            }
            tx.commit().unwrap()
        }
        let first = store.guest_discovery_claim(1).unwrap()[0].event_id.clone();
        let second = store.guest_discovery_claim(1).unwrap()[0].event_id.clone();
        assert_ne!(first, second);
        drop(store);
        let store = SqliteChatStore::open_tenant(&path, "host-a").unwrap();
        let third = store.guest_discovery_claim(1).unwrap()[0].event_id.clone();
        assert_ne!(third, first);
        assert_ne!(third, second);
        let again = store.guest_discovery_claim(1).unwrap()[0].event_id.clone();
        assert_eq!(again, first);
    }
}
