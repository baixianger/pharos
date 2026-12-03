//! Durable compaction of an explicitly leased run.
//!
//! The original message journal remains untouched. A summary replaces only the
//! frozen prefix when the run is next sent to a model.
use super::{rig_adapter, Coordinator, Lease};
use crate::{Error, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

fn now_ms() -> Result<u64> {
    Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| Error::Conflict)?.as_millis().try_into().map_err(|_| Error::Conflict)?)
}

fn measure(history: &[String]) -> serde_json::Value {
    let bytes: usize = history.iter().map(String::len).sum();
    serde_json::json!({"messageCount": history.len(), "serializedBytes": bytes, "estimatedTokens": bytes.saturating_add(3) / 4, "tokenEstimateMethod": "serialized_bytes_div_4"})
}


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
        let mut query = tx.prepare("SELECT seq,kind,body FROM sa_message WHERE run=?1 ORDER BY seq")?;
        let rows = query
            .query_map([&lease.run], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        let frozen_current = rows.last().ok_or(Error::Conflict)?.0;
        let active_user = rows.iter().rev().find(|(_, kind, _)| kind == "user")
            .map(|(seq, _, _)| *seq).ok_or(Error::Conflict)?;
        let through = rows.iter().rev().find(|(seq, _, _)| *seq < active_user)
            .map(|(seq, _, _)| *seq).ok_or(Error::Conflict)?;
        // A subsequent compaction must summarize the existing snapshot and its
        // uncovered suffix, rather than resurrecting the original prefix.
        let history = model_history_through(&tx, lease, through)?;
        if history.is_empty() {
            return Err(Error::Conflict);
        }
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
        // Only direct runs assembled by the current reconstruction logic can
        // assert that the snapshot covers the whole visible conversation.
        let complete_history: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-history' AND body='protocol-v1')",
            params![lease.channel, format!("internal-compact-history:{}", lease.run)],
            |r| r.get(0),
        )?;
        let before = measure(&history);
        let after = measure(std::slice::from_ref(&message));
        let summary_bytes = summary.len();
        let snapshot = serde_json::json!({"through": through, "message": message, "summary": summary, "completeHistory": complete_history, "historyFormat": if complete_history { "direct-protocol-v1" } else { "legacy" }}).to_string();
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
        if current != Some(frozen_current) || pending {
            return Err(Error::Conflict);
        }
        let id = format!("internal-compact:{}", lease.run);
        let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-compact'", params![lease.channel,id,snapshot])?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let event_id = format!("internal-compact-event:{}", lease.run);
        let event: Option<String> = tx.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,event_id], |r| r.get(0)).optional()?;
        if let Some(event) = event {
            let mut value: serde_json::Value = serde_json::from_str(&event).map_err(|_| Error::Conflict)?;
            if value["runId"].as_str() != Some(lease.run.as_str()) { return Err(Error::Conflict); }
            value["state"] = "complete".into();
            value["finishedAtMs"] = now_ms()?.into();
            value["throughSequence"] = through.into();
            value["before"] = before;
            value["after"] = after;
            value["summaryId"] = id.into();
            value["summaryBytes"] = summary_bytes.into();
            tx.execute("UPDATE sa_note SET body=?3 WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,event_id,value.to_string()])?;
        }
        let request_id = format!("internal-compact-request:{}", lease.run);
        tx.execute("UPDATE sa_note SET body='complete' WHERE channel=?1 AND id=?2 AND source='internal-compact-request' AND body='queued'", params![lease.channel, request_id])?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn model_history(db: &rusqlite::Connection, lease: &Lease) -> Result<Vec<String>> {
    model_history_through(db, lease, i64::MAX)
}

fn model_history_through(db: &rusqlite::Connection, lease: &Lease, limit: i64) -> Result<Vec<String>> {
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
        .transpose()?
        .filter(|s| s.through <= limit);
    let through = snapshot.as_ref().map_or(0, |s| s.through);
    let mut query =
        db.prepare("SELECT body FROM sa_message WHERE run=?1 AND seq>?2 AND seq<=?3 ORDER BY seq")?;
    let mut history: Vec<String> = query
        .query_map(params![lease.run, through, limit], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some(snapshot) = snapshot {
        history.insert(0, snapshot.message);
    }
    Ok(history)
}

impl Coordinator {
    /// Queue compaction for a ready run owned by the current membership. An
    /// idle conversation has no leased worker and returns Conflict. Submit a
    /// new turn first; compaction executes at the next safe worker checkpoint.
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
        let event_id = format!("internal-compact-event:{run}");
        let event = serde_json::json!({"runId":run,"state":"queued","trigger":"manual","requestedAtMs":now_ms()?,"finishedAtMs":null,"throughSequence":null,"before":null,"after":null,"summaryId":null,"summaryBytes":null,"errorCode":null});
        tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact-event') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-compact-event'", params![channel,event_id,event.to_string()])?;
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
        // A crash after the request started must not silently repeat a model call.
        let event_id = format!("internal-compact-event:{}", lease.run);
        let previous: Option<String> = self.db.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,event_id], |r| r.get(0)).optional()?;
        if let Some(body) = previous {
            let event: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
            if event["runId"].as_str() != Some(lease.run.as_str()) { return Err(Error::Conflict); }
            if event["state"] == "running" {
                let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                Self::check(&tx, lease)?;
                tx.execute("UPDATE sa_note SET body='failed' WHERE channel=?1 AND id=?2 AND source='internal-compact-request' AND body='queued'", params![lease.channel,id])?;
                tx.commit()?;
                return Ok(true);
            }
        }
        self.start_compaction_event(lease, "manual")?;
        let result = self.compact_run(lease, model);
        if result.is_err() { self.fail_compaction_event(lease)?; }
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
    fn start_compaction_event(&mut self, lease: &Lease, trigger: &str) -> Result<()> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        let id = format!("internal-compact-event:{}", lease.run);
        let existing: Option<String> = tx.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,id], |r| r.get(0)).optional()?;
        let requested = if trigger == "manual" { existing.as_deref().and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()).and_then(|v| v["requestedAtMs"].as_u64()).unwrap_or(now_ms()?) } else { now_ms()? };
        let event = serde_json::json!({"runId":lease.run,"state":"running","leaseEpoch":lease.epoch,"trigger":trigger,"requestedAtMs":requested,"finishedAtMs":null,"throughSequence":null,"before":null,"after":null,"summaryId":null,"summaryBytes":null,"errorCode":null});
        let changed = tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-compact-event') ON CONFLICT(channel,id) DO UPDATE SET body=excluded.body WHERE source='internal-compact-event'", params![lease.channel,id,event.to_string()])?;
        if changed != 1 { return Err(Error::Conflict); }
        tx.commit()?;
        Ok(())
    }

    fn fail_compaction_event(&mut self, lease: &Lease) -> Result<()> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, lease)?;
        let id = format!("internal-compact-event:{}", lease.run);
        let body: String = tx.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,id], |r| r.get(0))?;
        let mut event: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
        if event["runId"].as_str() != Some(lease.run.as_str()) { return Err(Error::Conflict); }
        event["state"] = "failed".into();
        event["finishedAtMs"] = now_ms()?.into();
        event["errorCode"] = "compact_failed".into();
        tx.execute("UPDATE sa_note SET body=?3 WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,id,event.to_string()])?;
        tx.commit()?;
        Ok(())
    }

    pub fn compact_automatic(&mut self, lease: &Lease, model: &mut impl Summarizer) -> Result<bool> {
        Self::check(&self.db, lease)?;
        let eligible: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sa_message WHERE run=?1 AND seq < (SELECT MAX(seq) FROM sa_message WHERE run=?1 AND kind='user'))", [&lease.run], |r| r.get(0))?;
        if !eligible { return Ok(false); }
        let id = format!("internal-compact-event:{}", lease.run);
        let previous: Option<String> = self.db.query_row("SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact-event'", params![lease.channel,id], |r| r.get(0)).optional()?;
        if let Some(body) = previous {
            let event: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
            if event["runId"].as_str() != Some(lease.run.as_str()) { return Err(Error::Conflict); }
            if event["state"] == "running" {
                // Only a distinctly newer valid lease may replace an interrupted
                // pure-summary attempt. The old lease cannot commit a snapshot.
                match event["leaseEpoch"].as_i64() {
                    Some(epoch) if epoch != lease.epoch => {},
                    _ => return Err(Error::Conflict),
                }
            }
        }
        self.start_compaction_event(lease, "automatic")?;
        let result = self.compact_run(lease, model);
        if result.is_err() { self.fail_compaction_event(lease)?; }
        result.map(|()| true)
    }

    /// Caller must authorize the tenant and channel before reading. Direct runs
    /// remain private to their exact owner membership.
    pub fn compaction_details(&self, channel: &str, principal: &str, membership: &str) -> Result<Option<serde_json::Value>> {
        let row: Option<(String, String)> = self.db.query_row(
            "SELECT r.id,n.body FROM sa_note n JOIN sa_run r ON n.id='internal-compact-event:' || r.id LEFT JOIN sa_direct d ON d.run=r.id WHERE n.channel=?1 AND n.source='internal-compact-event' AND r.channel=?1 AND ((d.run IS NOT NULL AND d.owner=?2 AND d.member_instance=?3) OR d.run IS NULL) ORDER BY json_extract(n.body,'$.requestedAtMs') DESC,r.rowid DESC LIMIT 1",
            params![channel,principal,membership], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()?;
        row.map(|(run, body)| {
            let mut value: serde_json::Value = serde_json::from_str(&body).map_err(|_| Error::Conflict)?;
            if value["runId"].as_str() != Some(run.as_str()) { return Err(Error::Conflict); }
            if value["state"] == "running" {
                let active = if let Some(epoch) = value["leaseEpoch"].as_i64() {
                    self.db.query_row("SELECT EXISTS(SELECT 1 FROM sa_channel c JOIN sa_run r ON r.id=c.active_run WHERE c.channel=?1 AND c.active_run=?2 AND c.epoch=?3 AND r.status='running')", params![channel,run,epoch], |r| r.get::<_, bool>(0))?
                } else { false };
                if !active {
                    value["state"] = "interrupted".into();
                    value["errorCode"] = "interrupted".into();
                }
            }
            if let Some(object) = value.as_object_mut() { object.remove("leaseEpoch"); }
            Ok(value)
        }).transpose()
    }
    /// Caller must authorize the tenant and channel, as for compaction_details.
    pub fn compaction_summary(&self, channel: &str, principal: &str, membership: &str) -> Result<Option<String>> {
        let Some(details) = self.compaction_details(channel, principal, membership)? else { return Ok(None) };
        if details["state"] != "complete" { return Ok(None); }
        let Some(run) = details["runId"].as_str() else { return Err(Error::Conflict) };
        let expected_id = format!("internal-compact:{run}");
        if details["summaryId"].as_str() != Some(expected_id.as_str()) { return Ok(None); }
        let Some(through) = details["throughSequence"].as_i64() else { return Ok(None) };
        let snapshot: Option<String> = self.db.query_row(
            "SELECT body FROM sa_note WHERE channel=?1 AND id=?2 AND source='internal-compact'",
            params![channel,expected_id], |r| r.get(0),
        ).optional()?;
        let Some(snapshot) = snapshot else { return Ok(None) };
        let value: serde_json::Value = serde_json::from_str(&snapshot).map_err(|_| Error::Conflict)?;
        if value["through"].as_i64() != Some(through) { return Ok(None); }
        Ok(value["summary"].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 65536).map(str::to_owned))
    }

    /// A single read transaction keeps the displayed event and summary aligned
    /// even while a worker completes or starts another compaction.
    pub fn compaction_view(&self, channel: &str, principal: &str, membership: &str) -> Result<serde_json::Value> {
        let tx = self.db.unchecked_transaction()?;
        let details = self.compaction_details(channel, principal, membership)?;
        let summary = self.compaction_summary(channel, principal, membership)?;
        tx.commit()?;
        Ok(serde_json::json!({"lastCompaction": details, "summary": summary}))
    }

}
