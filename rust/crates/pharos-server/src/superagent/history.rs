//! Projection of original direct-run increments, scoped to one private conversation.
use super::{rig_adapter, DirectOwner, Scope};
use sha2::{Digest, Sha256};
use crate::{Error, Result};
use rusqlite::{params, OptionalExtension, Transaction};
use rig_core::completion::message::Message;

pub(super) fn project_direct(tx: &Transaction<'_>, scope: &Scope, owner: &DirectOwner, destination: &str) -> Result<()> {
    // Old completeHistory covered prose only, so it cannot certify protocol pairs.
    let snapshot: Option<(i64, String)> = tx.query_row(
        "SELECT r.rowid,n.body FROM sa_direct d JOIN sa_run r ON r.id=d.run JOIN sa_note n ON n.channel=d.channel AND n.id='internal-compact:' || d.run AND n.source='internal-compact' WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND r.model_ref=?5 AND r.status='complete' AND json_valid(n.body) AND json_extract(n.body,'$.completeHistory')=1 AND json_extract(n.body,'$.historyFormat')='direct-protocol-v1' ORDER BY r.rowid DESC LIMIT 1",
        params![scope.channel,scope.agent,owner.principal,owner.member_instance,scope.model_ref], |r| Ok((r.get(0)?,r.get(1)?))
    ).optional()?;
    let mut after = 0;
    if let Some((rowid, value)) = snapshot {
        let value: serde_json::Value = serde_json::from_str(&value).map_err(|_| Error::UnsupportedDatabase)?;
        let message = value["message"].as_str().ok_or(Error::UnsupportedDatabase)?;
        let _: Message = serde_json::from_str(message).map_err(|_| Error::UnsupportedDatabase)?;
        insert(tx,destination,"user",message)?;
        tx.execute("INSERT INTO sa_note(channel,id,body,source) VALUES(?1,?2,?3,'internal-context-summary')",
            params![scope.channel, format!("internal-context-summary:{destination}"), hex::encode(Sha256::digest(message.as_bytes()))])?;
        after = rowid;
    }
    let available = super::configured_model::tool_definitions().map_err(|_| Error::Conflict)?;
    let rows: Vec<(String,String,String)> = {
        let mut q=tx.prepare("SELECT r.id,d.body,r.status FROM sa_direct d JOIN sa_run r ON r.id=d.run WHERE d.channel=?1 AND d.agent=?2 AND d.owner=?3 AND d.member_instance=?4 AND r.model_ref=?5 AND r.rowid>=?6 AND r.status IN ('complete','model_error','budget','cancelled','expired') ORDER BY r.rowid")?;
        let rows=q.query_map(params![scope.channel,scope.agent,owner.principal,owner.member_instance,scope.model_ref,after], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<_>>()?; rows
    };
    for (run, body, status) in rows {
        let user=rig_adapter::user_message(&body).map_err(|_| Error::Conflict)?;
        insert(tx,destination,"user",&user)?;
        // The last user row is this run's own direct input; earlier rows were copied history.
        let start: i64=tx.query_row("SELECT MAX(seq) FROM sa_message WHERE run=?1 AND kind='user'",[&run],|r|r.get(0))?;
        let messages: Vec<String> = {
            let mut q=tx.prepare("SELECT body FROM sa_message WHERE run=?1 AND kind='assistant' AND seq>?2 ORDER BY seq")?;
            let rows=q.query_map(params![run,start],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?; rows
        };
        for raw in messages {
            let parsed: Message=serde_json::from_str(&raw).map_err(|_| Error::UnsupportedDatabase)?;
            let Message::Assistant(assistant)=parsed else { return Err(Error::UnsupportedDatabase); };
            let turn=rig_adapter::completed_turn(assistant).map_err(|_| Error::UnsupportedDatabase)?;
            if turn.calls.is_empty() { insert(tx,destination,"assistant",&raw)?; continue; }
            let mut completed=Vec::new();
            for call in &turn.calls {
                let row: Option<(String,String,String,Option<String>)> = tx.query_row("SELECT operation,name,arguments,receipt FROM sa_tool WHERE run=?1 AND call_id=?2 AND state='complete'",params![run,call.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
                if let Some((operation,name,args,Some(receipt)))=row {
                    if name != call.name || args != call.arguments { return Err(Error::UnsupportedDatabase); }
                    completed.push((call,operation,receipt));
                }
            }
            if status == "complete" && completed.len() != turn.calls.len() {
                return Err(Error::UnsupportedDatabase);
            }
            if completed.len()==turn.calls.len() && turn.calls.iter().all(|call| available.iter().any(|tool| tool.name.as_str()==call.name)) {
                insert(tx,destination,"assistant",&raw)?;
                for (call,_,receipt) in completed { let result=rig_adapter::result_message(call,&receipt).map_err(|_| Error::UnsupportedDatabase)?; insert(tx,destination,"tool",&result)?; }
            } else {
                // No orphan tool-call messages: surface only ledger-confirmed receipts.
                for (call,operation,receipt) in completed {
                    let fact=serde_json::json!({"kind":"confirmed_tool_receipt","runId":run,"operationId":operation,"tool":call.name,"receipt":receipt,"runStatus":status}).to_string();
                    let text=rig_adapter::user_message(&fact).map_err(|_| Error::Conflict)?;
                    insert(tx,destination,"user",&text)?;
                }
            }
        }
        if status != "complete" {
            let marker=rig_adapter::user_message(&serde_json::json!({"kind":"prior_run_status","runId":run,"status":status}).to_string()).map_err(|_| Error::Conflict)?;
            insert(tx,destination,"user",&marker)?;
        }
    }
    Ok(())
}
fn insert(tx: &Transaction<'_>, run: &str, kind: &str, body: &str) -> Result<()> {
    tx.execute("INSERT INTO sa_message(run,kind,body) VALUES(?1,?2,?3)",params![run,kind,body])?;
    Ok(())
}
