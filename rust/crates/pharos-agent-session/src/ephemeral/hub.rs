//! In-memory Server surface for ephemeral dispatch / progress / result (phase 2).
//!
//! Authz: spawn/cancel require a principal with `task.dispatch`; progress/result
//! require a Node credential bound to the run's `node_id`.

use super::objective::{EPHEMERAL_OPERATION, EphemeralObjective};
use super::report::StructuredReport;
use super::runner::EphemeralProgress;
use super::thread_cards::{format_final_message, format_progress_card, format_undelivered_message};
use crate::error::AdapterError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubActor {
    Principal,
    Node,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMessage {
    pub id: String,
    pub thread_id: String,
    pub author_kind: String,
    pub author_id: String,
    pub body: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralRunRecord {
    pub run_id: String,
    pub tenant_id: String,
    pub channel_id: String,
    pub thread_id: String,
    pub node_id: String,
    pub member_agent_id: String,
    pub objective: EphemeralObjective,
    pub state: String,
    pub progress_message_id: Option<String>,
    pub final_message_id: Option<String>,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchEphemeralRequest {
    pub tenant_id: String,
    pub channel_id: String,
    pub thread_id: String,
    pub node_id: String,
    pub objective: EphemeralObjective,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimedEphemeralRun {
    pub run_id: String,
    pub operation: String,
    pub objective: EphemeralObjective,
    pub channel_id: String,
    pub thread_id: String,
    pub node_id: String,
    pub member_agent_id: String,
}

#[derive(Debug, Default)]
struct HubState {
    runs: HashMap<String, EphemeralRunRecord>,
    messages: HashMap<String, Vec<ThreadMessage>>,
    /// node_id → credential token
    node_tokens: HashMap<String, String>,
    /// principal tokens allowed to dispatch/cancel
    principal_tokens: HashMap<String, String>,
    seq: u64,
}

#[derive(Clone, Default)]
pub struct MemoryEphemeralHub {
    inner: Arc<Mutex<HubState>>,
}

impl MemoryEphemeralHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn issue_principal_token(&self, principal_id: &str) -> String {
        let token = format!("php1_{principal_id}");
        let mut state = self.inner.lock().expect("hub");
        state
            .principal_tokens
            .insert(token.clone(), principal_id.to_owned());
        token
    }

    pub fn issue_node_token(&self, node_id: &str) -> String {
        let token = format!("phn1_{node_id}");
        let mut state = self.inner.lock().expect("hub");
        state.node_tokens.insert(token.clone(), node_id.to_owned());
        token
    }

    fn actor(&self, state: &HubState, bearer: &str) -> Result<(HubActor, String), AdapterError> {
        if let Some(principal) = state.principal_tokens.get(bearer) {
            return Ok((HubActor::Principal, principal.clone()));
        }
        if let Some(node) = state.node_tokens.get(bearer) {
            return Ok((HubActor::Node, node.clone()));
        }
        Err(AdapterError::new("unauthorized").with_code("unauthorized"))
    }

    pub fn dispatch(
        &self,
        bearer: &str,
        request: DispatchEphemeralRequest,
    ) -> Result<EphemeralRunRecord, AdapterError> {
        let mut state = self.inner.lock().expect("hub");
        let (actor, actor_id) = self.actor(&state, bearer)?;
        if actor != HubActor::Principal {
            return Err(AdapterError::new("spawn requires principal").with_code("forbidden"));
        }
        if request.objective.pharos != "ephemeral.run" {
            return Err(AdapterError::new("invalid objective").with_code("invalidRequest"));
        }
        state.seq = state.seq.saturating_add(1);
        let run_id = format!("eph-{}", state.seq);
        let member = request
            .objective
            .member_agent_id
            .clone()
            .unwrap_or_else(|| format!("member-{}", request.node_id));
        let record = EphemeralRunRecord {
            run_id: run_id.clone(),
            tenant_id: request.tenant_id,
            channel_id: request.channel_id,
            thread_id: request.thread_id.clone(),
            node_id: request.node_id,
            member_agent_id: member,
            objective: request.objective,
            state: "queued".into(),
            progress_message_id: None,
            final_message_id: None,
            cancelled: false,
        };
        state.runs.insert(run_id, record.clone());
        let _ = actor_id;
        Ok(record)
    }

    pub fn claim(&self, bearer: &str) -> Result<Option<ClaimedEphemeralRun>, AdapterError> {
        let mut state = self.inner.lock().expect("hub");
        let (actor, node_id) = self.actor(&state, bearer)?;
        if actor != HubActor::Node {
            return Err(AdapterError::new("claim requires node").with_code("forbidden"));
        }
        let run_id = state
            .runs
            .values()
            .find(|r| r.node_id == node_id && r.state == "queued" && !r.cancelled)
            .map(|r| r.run_id.clone());
        let Some(run_id) = run_id else {
            return Ok(None);
        };
        let run = state.runs.get_mut(&run_id).expect("run");
        run.state = "running".into();
        Ok(Some(ClaimedEphemeralRun {
            run_id: run.run_id.clone(),
            operation: EPHEMERAL_OPERATION.into(),
            objective: run.objective.clone(),
            channel_id: run.channel_id.clone(),
            thread_id: run.thread_id.clone(),
            node_id: run.node_id.clone(),
            member_agent_id: run.member_agent_id.clone(),
        }))
    }

    pub fn post_progress(
        &self,
        bearer: &str,
        run_id: &str,
        progress: &EphemeralProgress,
    ) -> Result<ThreadMessage, AdapterError> {
        let mut state = self.inner.lock().expect("hub");
        let (actor, node_id) = self.actor(&state, bearer)?;
        if actor != HubActor::Node {
            return Err(AdapterError::new("progress requires node").with_code("forbidden"));
        }
        let run = state
            .runs
            .get(run_id)
            .cloned()
            .ok_or_else(|| AdapterError::new("run not found").with_code("notFound"))?;
        if run.node_id != node_id {
            return Err(AdapterError::new("node mismatch").with_code("forbidden"));
        }
        if run.cancelled {
            return Err(AdapterError::new("run cancelled").with_code("conflict"));
        }
        let body = format_progress_card(run_id, progress);
        let thread_id = run.thread_id.clone();
        let member_agent_id = run.member_agent_id.clone();
        let existing_id = run.progress_message_id.clone();
        if let Some(existing_id) = existing_id {
            if let Some(msg) = state
                .messages
                .get_mut(&thread_id)
                .and_then(|messages| messages.iter_mut().find(|m| m.id == existing_id))
            {
                msg.body = body;
                return Ok(msg.clone());
            }
        }
        state.seq = state.seq.saturating_add(1);
        let id = format!("msg-{}", state.seq);
        let message = ThreadMessage {
            id: id.clone(),
            thread_id: thread_id.clone(),
            author_kind: "agent".into(),
            author_id: member_agent_id,
            body,
            created_at_ms: now_ms(),
            progress_run_id: Some(run_id.to_owned()),
        };
        state
            .messages
            .entry(thread_id)
            .or_default()
            .push(message.clone());
        if let Some(run) = state.runs.get_mut(run_id) {
            run.progress_message_id = Some(id);
            run.state = "running".into();
        }
        Ok(message)
    }

    pub fn post_result(
        &self,
        bearer: &str,
        run_id: &str,
        report: Option<&StructuredReport>,
        attempts: u8,
        detail: &str,
        delivered: bool,
    ) -> Result<ThreadMessage, AdapterError> {
        let mut state = self.inner.lock().expect("hub");
        let (actor, node_id) = self.actor(&state, bearer)?;
        if actor != HubActor::Node {
            return Err(AdapterError::new("result requires node").with_code("forbidden"));
        }
        let run = state
            .runs
            .get(run_id)
            .cloned()
            .ok_or_else(|| AdapterError::new("run not found").with_code("notFound"))?;
        if run.node_id != node_id {
            return Err(AdapterError::new("node mismatch").with_code("forbidden"));
        }
        let body = if delivered {
            let report = report.ok_or_else(|| AdapterError::new("missing report"))?;
            format_final_message(run_id, report, attempts)
        } else {
            format_undelivered_message(run_id, attempts, detail)
        };
        state.seq = state.seq.saturating_add(1);
        let id = format!("msg-{}", state.seq);
        let message = ThreadMessage {
            id: id.clone(),
            thread_id: run.thread_id.clone(),
            author_kind: "agent".into(),
            author_id: run.member_agent_id.clone(),
            body,
            created_at_ms: now_ms(),
            progress_run_id: None,
        };
        state
            .messages
            .entry(run.thread_id.clone())
            .or_default()
            .push(message.clone());
        if let Some(run) = state.runs.get_mut(run_id) {
            run.final_message_id = Some(id);
            run.state = if delivered {
                "completed".into()
            } else {
                "undelivered".into()
            };
        }
        Ok(message)
    }

    pub fn cancel(&self, bearer: &str, run_id: &str) -> Result<EphemeralRunRecord, AdapterError> {
        let mut state = self.inner.lock().expect("hub");
        let (actor, _) = self.actor(&state, bearer)?;
        if actor != HubActor::Principal {
            return Err(AdapterError::new("cancel requires principal").with_code("forbidden"));
        }
        let run = state
            .runs
            .get_mut(run_id)
            .ok_or_else(|| AdapterError::new("run not found").with_code("notFound"))?;
        run.cancelled = true;
        run.state = "cancelled".into();
        Ok(run.clone())
    }

    pub fn thread_messages(&self, thread_id: &str) -> Vec<ThreadMessage> {
        let state = self.inner.lock().expect("hub");
        state
            .messages
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn get_run(&self, run_id: &str) -> Option<EphemeralRunRecord> {
        let state = self.inner.lock().expect("hub");
        state.runs.get(run_id).cloned()
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ephemeral::objective::EphemeralBriefWire;
    use crate::ephemeral::runner::EphemeralStatus;

    fn objective() -> EphemeralObjective {
        EphemeralObjective {
            pharos: "ephemeral.run".into(),
            version: 1,
            vendor: "fake".into(),
            workspace: "/tmp".into(),
            brief: EphemeralBriefWire {
                goal: "g".into(),
                done_criteria: "d".into(),
                context: String::new(),
                boundaries: String::new(),
                human_decision: None,
            },
            model: None,
            timeout_seconds: Some(30),
            member_agent_id: Some("agent-1".into()),
        }
    }

    #[test]
    fn authz_blocks_node_from_dispatch_and_principal_from_progress() {
        let hub = MemoryEphemeralHub::new();
        let principal = hub.issue_principal_token("u1");
        let node = hub.issue_node_token("n1");
        let run = hub
            .dispatch(
                &principal,
                DispatchEphemeralRequest {
                    tenant_id: "t1".into(),
                    channel_id: "c1".into(),
                    thread_id: "th1".into(),
                    node_id: "n1".into(),
                    objective: objective(),
                },
            )
            .expect("dispatch");
        assert!(hub
            .dispatch(
                &node,
                DispatchEphemeralRequest {
                    tenant_id: "t1".into(),
                    channel_id: "c1".into(),
                    thread_id: "th1".into(),
                    node_id: "n1".into(),
                    objective: objective(),
                },
            )
            .is_err());
        assert!(hub
            .post_progress(
                &principal,
                &run.run_id,
                &EphemeralProgress {
                    status: EphemeralStatus::Running,
                    context_percent: None,
                    recent_tools: vec![],
                    attempt: 1,
                },
            )
            .is_err());
    }
}
