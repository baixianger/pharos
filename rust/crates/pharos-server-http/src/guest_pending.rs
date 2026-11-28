//! Pending invitation withdrawal/decline. Included only when the matching
//! chat transaction methods and discovery revision-2 events are available.
use super::*;
use pharos_server::guest_human::HumanGuestIdentity;

async fn withdraw_agent<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let result = tokio::task::spawn_blocking(move || -> Result<(), Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let p = session(&s, &h).await?;
            let (m, rt) = member(&s, &p, &host).await?;
            rt.guest_revoke_invite(&actor(p, m), &id).map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(())) => res(StatusCode::OK, json!({"revoked":true})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn decline_agent<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let result = tokio::task::spawn_blocking(move || -> Result<(), Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let p = session(&s, &h).await?;
            let rt = runtime(&s, &host)?;
            let v = rt.guest_invite_record(&id).map_err(map)?;
            let (m, home) = member(&s, &p, &v.identity.home_tenant_id).await?;
            let a = Registry::open(&home)
                .and_then(|r| r.candidate_by_id(&v.identity.agent_id))
                .map_err(|_| fail(StatusCode::NOT_FOUND, "notFound"))?;
            if p != v.identity.owner_principal_id
                || m != v.identity.owner_membership_id
                || a.owner != p
                || a.membership != m
            {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            issuer_live(&s, &host, &v.issuer_principal_id, &v.issuer_membership_id).await?;
            rt.guest_decline_invite(&v.identity, &id).map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(())) => res(StatusCode::OK, json!({"declined":true})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn withdraw_human<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let result = tokio::task::spawn_blocking(move || -> Result<(), Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let p = session(&s, &h).await?;
            let (m, rt) = member(&s, &p, &host).await?;
            rt.human_guest_revoke_invite(&actor(p, m), &id).map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(())) => res(StatusCode::OK, json!({"revoked":true})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn decline_human<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let result = tokio::task::spawn_blocking(move || -> Result<(), Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let p = session(&s, &h).await?;
            let rt = runtime(&s, &host)?;
            let v = rt.human_guest_invite_record(&id).map_err(map)?;
            let (m, _) = member(&s, &p, &v.identity.home_tenant_id).await?;
            let identity = HumanGuestIdentity {
                home_tenant_id: v.identity.home_tenant_id.clone(),
                principal_id: p,
                membership_id: m,
            };
            if identity != v.identity {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            issuer_live(&s, &host, &v.issuer_principal_id, &v.issuer_membership_id).await?;
            rt.human_guest_decline_invite(&identity, &id).map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(())) => res(StatusCode::OK, json!({"declined":true})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
pub(super) fn routes<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
) -> Router<Arc<App<S, A>>> {
    Router::new()
        .route(
            "/api/v1/tenants/{host}/guest-invitations/{invite}/revoke",
            post(withdraw_agent::<S, A>),
        )
        .route(
            "/api/v1/guest-invitations/{host}/{invite}/decline",
            post(decline_agent::<S, A>),
        )
        .route(
            "/api/v1/tenants/{host}/human-guest-invitations/{invite}/revoke",
            post(withdraw_human::<S, A>),
        )
        .route(
            "/api/v1/human-guest-invitations/{host}/{invite}/decline",
            post(decline_human::<S, A>),
        )
}
