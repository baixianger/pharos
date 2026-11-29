//! Test-only helper for a disposable running Host and its real BetterAuth store.
//! Flow: owner POST /api/v1/tenants/{tenant}/invitations; invitee POST
//! /api/v1/invitations/accept; POST /auth/sign-in/email; GET /auth/get-session;
//! owner PUT /api/v1/tenants/{tenant}/channels/{channel}/members/{principal}.
//! No SQL writes, provider messages, or owner removal. Never log the cookie/token.
use axum::http::header;
use pharos_server::{
    TenantId,
    bootstrap::open_ready,
    collaboration::{ChatActor, ChatActorKind},
};
use serde_json::{Value, json};
use std::path::Path;

pub struct SecondReviewer {
    pub cookie: String,
    pub actor: ChatActor,
}

pub async fn create_second_reviewer(
    client: &reqwest::Client,
    base: &str,
    host_authority: &str,
    origin: &str,
    root: &Path,
    tenant: &str,
    channel: &str,
    owner_cookie: &str,
    email: &str,
    synthetic_password: &str,
) -> SecondReviewer {
    let invitation = client
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, host_authority)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, owner_cookie)
        .json(&json!({"email": email, "role": "member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invitation.status(), reqwest::StatusCode::OK);
    let invitation: Value = invitation.json().await.unwrap();
    let token = invitation["acceptLink"]
        .as_str()
        .unwrap()
        .split_once("#token=")
        .unwrap()
        .1;
    let accepted = client
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, host_authority)
        .header(header::ORIGIN, origin)
        .json(&json!({"token":token,"name":"Evidence reviewer","password":synthetic_password}))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::OK);
    let login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, host_authority)
        .header(header::ORIGIN, origin)
        .json(&json!({"email":email,"password":synthetic_password}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), reqwest::StatusCode::OK);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let session = client
        .get(format!("{base}/auth/get-session"))
        .header(header::HOST, host_authority)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(session.status(), reqwest::StatusCode::OK);
    let session: Value = session.json().await.unwrap();
    let principal = session["user"]["id"].as_str().unwrap().to_owned();
    let handles = open_ready(root).await.unwrap();
    let tenant_id = TenantId::parse(tenant).unwrap();
    let membership = handles
        .tenants
        .membership_id(&principal, &tenant_id)
        .await
        .unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal,
        membership_instance: membership,
        session_ref: None,
    };
    set_reviewer_membership(
        client,
        base,
        host_authority,
        origin,
        tenant,
        channel,
        owner_cookie,
        &actor.actor_id,
        true,
    )
    .await;
    SecondReviewer { cookie, actor }
}

/// Revocation removes only the second user's Channel membership. Regrant uses
/// the same current BetterAuth membership, leaving the sole owner untouched.
pub async fn set_reviewer_membership(
    client: &reqwest::Client,
    base: &str,
    host_authority: &str,
    origin: &str,
    tenant: &str,
    channel: &str,
    owner_cookie: &str,
    principal: &str,
    enabled: bool,
) {
    let url = format!("{base}/api/v1/tenants/{tenant}/channels/{channel}/members/{principal}");
    let req = if enabled {
        client.put(url).json(&json!({"role":"reviewer"}))
    } else {
        client.delete(url)
    };
    let response = req
        .header(header::HOST, host_authority)
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, owner_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
}
