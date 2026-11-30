//! Durable compaction of an explicitly leased run.
//!
//! The original message journal remains untouched. A summary replaces only the
//! frozen prefix when the run is next sent to a model.
use super::{rig_adapter, Coordinator, Lease};
use crate::{Error, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

struct Snapshot {
    through: i64,
    message: String,
}

/// The host supplies a model configured without tools. Its output must be a
/// plain summary; tool execution is never part of compaction.
pub trait Summarizer {
    fn summarize(&mut self, history: &[String]) -> std::result::Result<String, String>;
}

impl Coordinator {
    /// Compact only while holding the run's ordinary channel lease. The caller
    /// authenticates and authorizes the operation before acquiring the lease.
    pub fn compact_run(&mut self, lease: &Lease, model: &mut impl Summarizer) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state!='complete')",
            [&lease.run],
            |r| r.get(0),
        )?;
        if pending {
            return Err(Error::Conflict);
        }
        let mut query = tx.prepare("SELECT seq,body FROM sa_message WHERE run=?1 ORDER BY seq")?;
        let rows = query
            .query_map([&lease.run], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        let through = rows.last().ok_or(Error::Conflict)?.0;
        let history: Vec<String> = rows.into_iter().map(|(_, body)| body).collect();
        tx.commit()?;

        let summary = model.summarize(&history).map_err(|_| Error::Conflict)?;
        if summary.trim().is_empty() || summary.len() > 65536 {
            return Err(Error::InvalidPath);
        }
        let message = rig_adapter::user_message(&format!("Prior conversation summary:\n{summary}"))
            .map_err(|_| Error::InvalidPath)?;
        if message.len() >= history.iter().map(String::len).sum::<usize>() {
            return Err(Error::Conflict);
        }
        let snapshot = serde_json::json!({"through": through, "message": message}).to_string();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        let current: Option<i64> = tx.query_row(
            "SELECT MAX(seq) FROM sa_message WHERE run=?1",
            [&lease.run],
            |r| r.get(0),
        )?;
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_tool WHERE run=?1 AND state!='complete')",
            [&lease.run],
            |r| r.get(0),
        )?;
        if current != Some(through) || pending {
            return Err(Error::Conflict);
        }
        let id = format!("internal-compact:{}", lease.run);
        let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-compact'", params![lease.channel,id,snapshot])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let request_id = format!("internal-compact-request:{}", lease.run);
        tx.execute("UPDATE sa_note SET body='complete' WHERE channel=?1 AND id=?2 AND source='internal-compact-request' AND body='queued'", params![lease.channel, request_id])?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn model_history(db: &rusqlite::Connection, lease: &Lease) -> Result<Vec<String>> {
    let id = format!("internal-compact:{}", lease.run);
    let snapshot: Option<String> = db
        .query_row(
            "SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact'",
            params![lease.channel, id],
            |r| r.get(0),
        )
        .optional()?;
    let snapshot = snapshot
        .map(|v| {
            let value: serde_json::Value =
                serde_json::from_str(&v).map_err(|_| Error::UnsupportedDatabase)?;
            Ok::<_, Error>(Snapshot {
                through: value["through"]
                    .as_i64()
                    .ok_or(Error::UnsupportedDatabase)?,
                message: value["message"]
                    .as_str()
                    .ok_or(Error::UnsupportedDatabase)?
                    .to_owned(),
            })
        })
        .transpose()?;
    let through = snapshot.as_ref().map_or(0, |s| s.through);
    let mut query =
        db.prepare("SELECT body FROM sa_message WHERE run=?1 AND seq>?2 ORDER BY seq")?;
    let mut history: Vec<String> = query
        .query_map(params![lease.run, through], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some(snapshot) = snapshot {
        history.insert(0, snapshot.message);
    }
    Ok(history)
}

impl Coordinator {
    /// Queue a request for a ready run owned by the current membership.
    pub fn request_compaction(
        &mut self,
        channel: &str,
        principal: &str,
        membership: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run: Option<String> = tx.query_row(
            "SELECT r.id FROM sa_run r LEFT JOIN sa_direct d ON d.run=r.id WHERE r.channel=?1 AND r.status='ready' AND ((d.run IS NOT NULL AND d.owner=?2 AND d.member_instance=?3) OR (d.run IS NULL AND r.principal=?2 AND r.member_instance=?3)) ORDER BY r.rowid DESC LIMIT 1",
            params![channel, principal, membership], |r| r.get(0),
        ).optional()?;
        let run = run.ok_or(Error::Conflict)?;
        let id = format!("internal-compact-request:{run}");
        let changed = tx.execute(
            "INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,'queued','internal-compact-request') ON CONFLICT(channel,id) DO UPDATE SET body='queued' WHERE source='internal-compact-request' AND body!='queued'",
            params![channel,id],
        )?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn compact_requested(&mut self, lease: &Lease, model: &mut impl Summarizer) -> Result<bool> {
        let id = format!("internal-compact-request:{}", lease.run);
        let state: Option<String> = self.db.query_row(
            "SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-request'",
            params![lease.channel,id], |r| r.get(0),
        ).optional()?;
        if state.as_deref() != Some("queued") {
            return Ok(false);
        }
        let result = self.compact_run(lease, model);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        tx.execute("UPDATE sa_note SET body=?3 WHERE channel=?1 AND id=?2 AND source='internal-compact-request' AND body='queued'", params![lease.channel,id,if result.is_ok() {"complete"} else {"failed"}])?;
        tx.commit()?;
        Ok(true)
    }
}

impl Coordinator {
    pub fn compaction_status(
        &self,
        channel: &str,
        principal: &str,
        membership: &str,
    ) -> Result<Option<String>> {
        self.db.query_row(
            "SELECT n.body FROM sa_note n JOIN sa_run r ON n.id='internal-compact-request:' || r.id LEFT JOIN sa_direct d ON d.run=r.id WHERE n.channel=?1 AND n.source='internal-compact-request' AND r.channel=?1 AND ((d.run IS NOT NULL AND d.owner=?2 AND d.member_instance=?3) OR (d.run IS NULL AND r.principal=?2 AND r.member_instance=?3)) ORDER BY r.rowid DESC LIMIT 1",
            params![channel,principal,membership], |r| r.get(0),
        ).optional().map_err(Into::into)
    }
}

impl Coordinator {
    pub fn record_compaction_usage(
        &mut self,
        lease: &Lease,
        usage: super::ModelUsage,
    ) -> Result<()> {
        let observed_at_ms: i64 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Conflict)?
            .as_millis()
            .try_into()
            .map_err(|_| Error::Conflict)?;
        let body = serde_json::json!({"runId":lease.run,"observedAtMs":observed_at_ms,"usage":{"inputTokens":usage.input_tokens,"outputTokens":usage.output_tokens,"totalTokens":usage.total_tokens}}).to_string();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,'internal:model-usage',?2,'internal-model-usage') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-model-usage'", params![lease.channel,body])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(())
    }
}
