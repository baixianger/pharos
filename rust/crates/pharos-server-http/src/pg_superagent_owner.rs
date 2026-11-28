//! Partial, unmounted PostgreSQL owner configuration transport.
//! Host readiness remains closed; no agent credential or provider settings accepted.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::put,
};
use pharos_server::{
    TenantId,
    business::{PgSubscriptionConfig, PgSuperAgentError, PgSuperAgentOwner},
    control::{ControlError, PgControlStore},
    identity::{CheckedIdentity, IdentityMembership, PgIdentityStore, PgSessionAuthority},
    superagent::configured_model::HostModelProfiles,
    tenant_access::MembershipAuthority,
};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashSet, sync::Arc};

struct App {
    authority: PgSessionAuthority,
    identity: PgIdentityStore,
    control: PgControlStore,
    profiles: Arc<HostModelProfiles>,
    origins: HashSet<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Issue {
    profile_id: String,
    agent_principal: String,
    agent_membership: String,
    agent: String,
    model_ref: String,
    binding_revision: i64,
    max_steps: i32,
    max_tools: i32,
    budget_ms: i64,
}
fn response(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":{"code":code}})),
    )
        .into_response()
}
fn error(e: PgSuperAgentError) -> Response {
    match e {
        PgSuperAgentError::Invalid => response(StatusCode::BAD_REQUEST, "invalidRequest"),
        PgSuperAgentError::Denied => response(StatusCode::FORBIDDEN, "forbidden"),
        PgSuperAgentError::Conflict => response(StatusCode::CONFLICT, "conflict"),
        PgSuperAgentError::UnknownCommit => response(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
        PgSuperAgentError::Unavailable
        | PgSuperAgentError::MissingCapability
        | PgSuperAgentError::ModelUnknown => {
            response(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}
fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let mut v = h.get_all(header::ORIGIN).iter();
    matches!((v.next(),v.next()),(Some(x),None) if x.to_str().ok().is_some_and(|x|allowed.contains(x)))
}
fn id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn valid(issue: &Issue) -> bool {
    [
        &issue.profile_id,
        &issue.agent_principal,
        &issue.agent_membership,
        &issue.agent,
        &issue.model_ref,
    ]
    .iter()
    .all(|s| id(s, 512))
        && issue.binding_revision > 0
        && (1..=32).contains(&issue.max_steps)
        && (0..=64).contains(&issue.max_tools)
        && (1..=3_600_000).contains(&issue.budget_ms)
}
async fn parse(h: &HeaderMap, b: Body) -> Result<Issue, Response> {
    let mut c = h.get_all(header::CONTENT_TYPE).iter();
    if !matches!((c.next(),c.next()),(Some(v),None) if v.to_str().ok().and_then(|x|x.split(';').next()).map(str::trim)==Some("application/json"))
    {
        return Err(response(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    let bytes = to_bytes(b, 16384)
        .await
        .map_err(|_| response(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    let value: Issue = serde_json::from_slice(&bytes)
        .map_err(|_| response(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    if !valid(&value) {
        return Err(response(StatusCode::BAD_REQUEST, "invalidRequest"));
    }
    Ok(value)
}
async fn owner(s: &App, h: &HeaderMap, tenant: &str) -> Result<PgSuperAgentOwner, Response> {
    let mut authorization = h.get_all(header::AUTHORIZATION).iter();
    let first = authorization.next();
    if authorization.next().is_some()
        || first.is_some_and(|v| {
            v.to_str()
                .ok()
                .is_none_or(|v| v.starts_with("Bearer pha1_"))
        })
    {
        return Err(response(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let proof = s
        .authority
        .authenticate(h)
        .await
        .map_err(|code| {
            if code == StatusCode::BAD_REQUEST {
                response(code, "invalidRequest")
            } else {
                response(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
        })?
        .ok_or_else(|| response(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let tenant =
        TenantId::parse(tenant).map_err(|_| response(StatusCode::FORBIDDEN, "forbidden"))?;
    let mapping = s
        .control
        .lookup_reserved_tenant(proof.principal(), &tenant)
        .await
        .map_err(|e| match e {
            ControlError::Denied => response(StatusCode::FORBIDDEN, "forbidden"),
            _ => response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let checked = CheckedIdentity::from(s.identity.clone());
    let members = IdentityMembership::new(&checked);
    let membership = members
        .membership_id(proof.principal(), &mapping.organization_id)
        .await
        .map_err(|_| response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
        .ok_or_else(|| response(StatusCode::FORBIDDEN, "forbidden"))?;
    PgSuperAgentOwner::open(
        &s.identity,
        &tenant,
        &proof,
        &membership,
        s.profiles.clone(),
    )
    .await
    .map_err(error)
}
async fn issue(
    State(s): State<Arc<App>>,
    Path((tenant, channel, subscription, version)): Path<(String, String, String, i64)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return response(StatusCode::FORBIDDEN, "forbidden");
    };
    if !id(&channel, 256) || !id(&subscription, 256) || version <= 0 {
        return response(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let owner = match owner(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let v = match parse(&h, b).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let config = PgSubscriptionConfig {
        id: &subscription,
        version,
        channel: &channel,
        agent_principal: &v.agent_principal,
        agent_membership: &v.agent_membership,
        agent: &v.agent,
        model_ref: &v.model_ref,
        binding_revision: v.binding_revision,
        max_steps: v.max_steps,
        max_tools: v.max_tools,
        budget_ms: v.budget_ms,
    };
    match owner.issue(config, &v.profile_id).await {
        Ok(()) => (
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response(),
        Err(e) => error(e),
    }
}
async fn revoke(
    State(s): State<Arc<App>>,
    Path((tenant, channel, subscription, version)): Path<(String, String, String, i64)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) {
        return response(StatusCode::FORBIDDEN, "forbidden");
    };
    if !id(&channel, 256) || !id(&subscription, 256) || version <= 0 {
        return response(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let owner = match owner(&s, &h, &tenant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match owner.revoke(&subscription, version, &channel).await {
        Ok(()) => (
            StatusCode::NO_CONTENT,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response(),
        Err(e) => error(e),
    }
}
/// Construct only from the same checked authority and the Host's installed
/// profile registry. Construction does not mount routes or claim Host readiness.
pub async fn postgres_superagent_owner_router(
    authority: PgSessionAuthority,
    profiles: Arc<HostModelProfiles>,
    origins: HashSet<String>,
) -> Result<Router, &'static str> {
    let identity = authority.checked_store();
    let control = PgControlStore::open(&identity)
        .await
        .map_err(|_| "control unavailable")?;
    Ok(Router::new().route("/api/v1/tenants/{tenant}/channels/{channel}/superagent/subscriptions/{subscription}/{version}",put(issue).delete(revoke)).with_state(Arc::new(App{authority,identity,control,profiles,origins})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dto_is_closed_and_bounded() {
        let good = json!({"profileId":"p","agentPrincipal":"u","agentMembership":"m","agent":"a","modelRef":"model","bindingRevision":1,"maxSteps":1,"maxTools":0,"budgetMs":100});
        let v: Issue = serde_json::from_value(good.clone()).unwrap();
        assert!(valid(&v));
        for key in ["credential", "env", "file", "digest"] {
            let mut bad = good.clone();
            bad[key] = json!("synthetic");
            assert!(serde_json::from_value::<Issue>(bad).is_err())
        }
        let mut bad = good.clone();
        bad["bindingRevision"] = json!(0);
        assert!(!valid(&serde_json::from_value::<Issue>(bad).unwrap()));
    }
    #[test]
    fn origin_and_uncertain_are_explicit() {
        let mut h = HeaderMap::new();
        h.append(header::ORIGIN, "https://fixture.invalid".parse().unwrap());
        let allow = HashSet::from(["https://fixture.invalid".to_owned()]);
        assert!(origin(&h, &allow));
        h.append(header::ORIGIN, "https://fixture.invalid".parse().unwrap());
        assert!(!origin(&h, &allow));
        assert_eq!(
            error(PgSuperAgentError::UnknownCommit).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
