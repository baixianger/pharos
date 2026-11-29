//! Trusted, replay-stable metadata for one Coordinator human-input operation.
//! This module does not store or decide HumanRequests; the shared chat store is
//! the single authority for those records.
use super::{Call, Scope};
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub allow_members: bool,
    pub max_wait_seconds: u32,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            allow_members: false,
            max_wait_seconds: 86_400,
        }
    }
}
fn nonempty(value: &Value, max: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.contains('\0'))
}
/// Construct before any external HumanRequest call, then durably persist the
/// returned value with the unknown tool intent. Recovery MUST reuse it verbatim.
pub fn prepare(
    scope: &Scope,
    run: &str,
    operation: &str,
    call: &Call,
    policy: Policy,
    remaining_ms: i64,
    now_seconds: i64,
) -> Result<Value> {
    if call.name != "request_human_input"
        || run.is_empty()
        || operation.is_empty()
        || call.id.is_empty()
        || !(60..=604_800).contains(&policy.max_wait_seconds)
        || remaining_ms <= 0
        || now_seconds <= 0
    {
        return Err(Error::Conflict);
    }
    let args: Value = serde_json::from_str(&call.arguments).map_err(|_| Error::Conflict)?;
    let object = args.as_object().ok_or(Error::Conflict)?;
    if object.len() != 4
        || !["threadId", "kind", "question", "options"]
            .iter()
            .all(|k| object.contains_key(*k))
    {
        return Err(Error::Conflict);
    }
    let thread = nonempty(&args["threadId"], 256).ok_or(Error::Conflict)?;
    let kind = args["kind"]
        .as_str()
        .filter(|k| matches!(*k, "approval" | "clarification" | "choice"))
        .ok_or(Error::Conflict)?;
    let question = nonempty(&args["question"], 8192).ok_or(Error::Conflict)?;
    let options = args["options"]
        .as_array()
        .filter(|a| a.len() <= 32 && (kind == "clarification" || !a.is_empty()))
        .ok_or(Error::Conflict)?;
    let mut ids = std::collections::HashSet::new();
    for item in options {
        let Some(o) = item.as_object() else {
            return Err(Error::Conflict);
        };
        if o.len() != 2 || !o.contains_key("id") || !o.contains_key("label") {
            return Err(Error::Conflict);
        }
        let id = nonempty(&item["id"], 128).ok_or(Error::Conflict)?;
        if nonempty(&item["label"], 1024).is_none() || !ids.insert(id) {
            return Err(Error::Conflict);
        }
    }
    let expires_at = now_seconds
        .checked_add(i64::from(policy.max_wait_seconds))
        .ok_or(Error::Conflict)?;
    let eligible = if kind == "approval" || !policy.allow_members {
        "reviewers"
    } else {
        "members"
    };
    let spec = json!({"kind":kind,"question":question,"options":options,"eligible":eligible,"expiresAt":expires_at});
    let material = json!({"tenant":scope.tenant,"channel":scope.channel,"principal":scope.principal,"memberInstance":scope.member_instance,"agent":scope.agent,"modelPin":scope.model_ref,"runId":run,"operationId":operation,"callId":call.id,"threadId":thread,"spec":spec,"remainingMs":remaining_ms});
    let hash = hex::encode(Sha256::digest(material.to_string().as_bytes()));
    Ok(
        json!({"version":1,"threadId":thread,"spec":spec,"source":{"kind":"coordinator","id":run,"revision":operation,"hash":hash},"remainingMs":remaining_ms}),
    )
}

/// Reject altered persisted intent or changed trusted policy before recovery.
pub fn verify(
    scope: &Scope,
    run: &str,
    operation: &str,
    call: &Call,
    policy: Policy,
    intent: &Value,
) -> bool {
    let Some(expires) = intent["spec"]["expiresAt"].as_i64() else {
        return false;
    };
    let Some(created) = expires.checked_sub(i64::from(policy.max_wait_seconds)) else {
        return false;
    };
    let Some(remaining) = intent["remainingMs"].as_i64() else {
        return false;
    };
    prepare(scope, run, operation, call, policy, remaining, created)
        .is_ok_and(|expected| expected == *intent)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Scope {
        Scope {
            tenant: "tenant".into(),
            channel: "channel".into(),
            principal: "owner".into(),
            member_instance: "member".into(),
            model_ref: "pin".into(),
            agent: "agent".into(),
        }
    }
    fn call(arguments: Value) -> Call {
        Call {
            id: "call".into(),
            name: "request_human_input".into(),
            arguments: arguments.to_string(),
        }
    }
    #[test]
    fn trusted_policy_and_source_are_frozen_and_model_cannot_widen() {
        let policy = Policy {
            allow_members: true,
            max_wait_seconds: 3600,
        };
        let input = call(
            json!({"threadId":"thread","kind":"approval","question":"Approve?","options":[{"id":"yes","label":"Yes"}]}),
        );
        let intent = prepare(&scope(), "run", "operation", &input, policy, 5000, 10000).unwrap();
        assert_eq!(intent["spec"]["eligible"], "reviewers");
        assert_eq!(intent["spec"]["expiresAt"], 13600);
        assert!(verify(
            &scope(),
            "run",
            "operation",
            &input,
            policy,
            &intent
        ));
        let mut altered = intent.clone();
        altered["spec"]["question"] = json!("different");
        assert!(!verify(
            &scope(),
            "run",
            "operation",
            &input,
            policy,
            &altered
        ));
        assert!(!verify(
            &scope(),
            "run",
            "other-operation",
            &input,
            policy,
            &intent
        ));
        let illegal = call(
            json!({"threadId":"thread","kind":"approval","question":"Approve?","options":[{"id":"yes","label":"Yes"}],"eligible":"members"}),
        );
        assert!(prepare(&scope(), "run", "operation", &illegal, policy, 5000, 10000).is_err());
        let choice = call(
            json!({"threadId":"thread","kind":"choice","question":"Choose","options":[{"id":"a","label":"A"}]}),
        );
        assert_eq!(
            prepare(&scope(), "run", "other", &choice, policy, 5000, 10000).unwrap()["spec"]
                ["eligible"],
            "members"
        );
        let duplicate = call(
            json!({"threadId":"thread","kind":"choice","question":"Choose","options":[{"id":"a","label":"A"},{"id":"a","label":"B"}]}),
        );
        assert!(prepare(&scope(), "run", "other", &duplicate, policy, 5000, 10000).is_err());
    }
}
