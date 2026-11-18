//! Explicit history reads; no proactive delivery or skill usage policy.
use super::{Options, Request, endpoint, token_file};
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;
type Error = (u8, String);
fn read(
    agent: &ureq::Agent,
    url: &Url,
    member: Option<&str>,
    owner: Option<&str>,
) -> Result<Value, Error> {
    let mut request = agent.get(url.as_str());
    if let Some(token) = member {
        request = request.set("x-pharos-member-token", token);
    }
    if let Some(token) = owner {
        request = request.set("authorization", &format!("Bearer {token}"));
    }
    let response = request.call().map_err(|error| match error {
        ureq::Error::Status(code, _) => (1, format!("HTTP {code}: context read rejected")),
        _ => (1, "context transport failed".into()),
    })?;
    response
        .into_json()
        .map_err(|_| (1, "invalid context response".into()))
}
pub(super) fn execute(
    options: &Options,
    request: &Request,
    operation: &str,
) -> Result<Value, Error> {
    let summary_config = if operation == "summary" {
        Some(super::summary::Config::from_options(options)?)
    } else {
        None
    };
    let member = options
        .get("--token-file")
        .map(token_file)
        .transpose()
        .map_err(|e| (1, e))?;
    let owner = options
        .get("--owner-token-file")
        .map(token_file)
        .transpose()
        .map_err(|e| (1, e))?;
    let mut url = endpoint(options, request).map_err(|e| (2, e))?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    let first = read(&agent, &url, member.as_deref(), owner.as_deref())?;
    if operation == "recent" {
        return Ok(first);
    }
    let scope = serde_json::to_value(request.scope.as_ref().expect("validated child")).unwrap();
    let snapshot = first["snapshotMessageId"].clone();
    let total = first["total"]
        .as_u64()
        .ok_or_else(|| (1, "context omitted total".into()))?;
    let mut page = first;
    let mut messages = Vec::new();
    loop {
        if page["conversation"] != scope
            || page["snapshotMessageId"] != snapshot
            || page["total"].as_u64() != Some(total)
            || page["oldest"] != true
        {
            return Err((1, "context page changed scope or snapshot".into()));
        }
        let rows = page["messages"]
            .as_array()
            .ok_or_else(|| (1, "context omitted messages".into()))?;
        messages.extend(rows.iter().cloned());
        if page["hasMore"].as_bool() == Some(false) {
            break;
        }
        let offset = page["nextOffset"]
            .as_u64()
            .filter(|n| *n == messages.len() as u64 && !rows.is_empty())
            .ok_or_else(|| (1, "context pagination did not advance".into()))?;
        let anchor = snapshot
            .as_str()
            .ok_or_else(|| (1, "context omitted snapshot anchor".into()))?;
        url.set_query(None);
        url.query_pairs_mut().extend_pairs([
            ("oldest", "true"),
            ("limit", "200"),
            ("offset", &offset.to_string()),
            ("snapshot", anchor),
        ]);
        page = read(&agent, &url, member.as_deref(), owner.as_deref())?;
    }
    if messages.len() as u64 != total {
        return Err((1, "context snapshot is incomplete".into()));
    }
    let full = json!({"conversation":scope,"messages":messages,"snapshotMessageId":snapshot,"total":total,"complete":true});
    if let Some(config) = summary_config {
        return super::summary::summarize(full, config);
    }
    Ok(full)
}
