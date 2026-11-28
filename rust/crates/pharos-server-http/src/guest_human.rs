//! Wire contract for independent human guest access. The cookie principal and
//! current home membership are resolved by the host; request bodies cannot
//! provide either membership instances or permissions implicitly.
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanInviteBody {
    pub home_tenant_id: String,
    pub principal_id: String,
    pub read: bool,
    pub post: bool,
    pub expires_at: i64,
    pub history_mode: String,
}
impl HumanInviteBody {
    pub fn valid(&self, host: &str) -> bool {
        fn id(s: &str) -> bool {
            !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
        }
        id(&self.home_tenant_id)
            && self.home_tenant_id != host
            && id(&self.principal_id)
            && self.read
            && self.expires_at > 0
            && matches!(self.history_mode.as_str(), "all" | "from_accept")
    }
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanRevokeBody {
    pub epoch: i64,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanMessageBody {
    pub body: String,
    pub reply_to_message_id: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanThreadBody {
    pub title: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HumanPage {
    pub after: Option<String>,
    pub limit: Option<u32>,
}
impl HumanPage {
    pub fn validate(self) -> Option<(Option<String>, u32)> {
        let limit = self.limit.unwrap_or(50);
        if !(1..=100).contains(&limit)
            || self.after.as_ref().is_some_and(|id| {
                id.is_empty() || id.len() > 256 || id.chars().any(char::is_control)
            })
        {
            return None;
        }
        Some((self.after, limit))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn human_invite_requires_explicit_history_and_rejects_injected_membership() {
        let valid = r#"{"homeTenantId":"B","principalId":"person","read":true,"post":false,"expiresAt":2000000000,"historyMode":"from_accept"}"#;
        assert!(serde_json::from_str::<HumanInviteBody>(valid)
            .unwrap()
            .valid("A"));
        assert!(!serde_json::from_str::<HumanInviteBody>(valid)
            .unwrap()
            .valid("B"));
        assert!(serde_json::from_str::<HumanInviteBody>(r#"{"homeTenantId":"B","principalId":"person","read":true,"post":false,"expiresAt":2000000000}"#).is_err());
        assert!(serde_json::from_str::<HumanInviteBody>(r#"{"homeTenantId":"B","principalId":"person","membershipId":"forged","read":true,"post":false,"expiresAt":2000000000,"historyMode":"all"}"#).is_err());
    }
    #[test]
    fn cursor_and_limit_are_bounded() {
        assert!(HumanPage {
            after: Some("id".into()),
            limit: Some(100)
        }
        .validate()
        .is_some());
        assert!(HumanPage {
            after: None,
            limit: Some(101)
        }
        .validate()
        .is_none());
        assert!(HumanPage {
            after: Some("".into()),
            limit: None
        }
        .validate()
        .is_none());
    }
}

// This module is included as a child of guest_channel when the human schema is
// available. `human_admit` only uses a cookie-authenticated human identity;
// an Agent credential and an Agent grant cannot satisfy it.
use super::*;
use pharos_server::guest_human::{HumanGuestIdentity, HumanGuestPrincipal};

struct HumanAdmission {
    runtime: TenantRuntime,
    principal: HumanGuestPrincipal,
}
async fn human_admit<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: &App<S, A>,
    h: &HeaderMap,
    home: &str,
    host: &str,
    grant_id: &str,
) -> Result<HumanAdmission, Response> {
    if home == host {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    let person = session(s, h).await?;
    let (membership, _) = member(s, &person, home).await?;
    let rt = runtime(s, host)?;
    let id = grant_id.to_owned();
    let (rt, grant) = tokio::task::spawn_blocking(move || {
        let grant = rt.human_guest_grant_record(&id)?;
        Ok::<_, pharos_server::Error>((rt, grant))
    })
    .await
    .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
    .map_err(map)?;
    let identity = HumanGuestIdentity {
        home_tenant_id: home.into(),
        principal_id: person,
        membership_id: membership,
    };
    if grant.identity != identity {
        return Err(fail(StatusCode::NOT_FOUND, "notFound"));
    }
    issuer_live(
        s,
        host,
        &grant.issuer_principal_id,
        &grant.issuer_membership_id,
    )
    .await?;
    Ok(HumanAdmission {
        runtime: rt,
        principal: HumanGuestPrincipal {
            identity,
            grant_id: grant.id,
            epoch: grant.epoch,
        },
    })
}
async fn human_guarded<S, A, T, F>(
    s: Arc<App<S, A>>,
    headers: HeaderMap,
    home: String,
    host: String,
    grant: String,
    expected: HumanGuestPrincipal,
    operation: F,
) -> Result<T, Response>
where
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
    T: Send + 'static,
    F: FnOnce(TenantRuntime, HumanGuestPrincipal) -> pharos_server::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        let fresh = executor.block_on(human_admit(&s, &headers, &home, &host, &grant))?;
        if fresh.principal != expected {
            return Err(fail(StatusCode::NOT_FOUND, "notFound"));
        }
        operation(fresh.runtime, fresh.principal).map_err(map)
    })
    .await
    .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
}
async fn human_threads<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    Query(page): Query<HumanPage>,
) -> Response {
    let (after, limit) = match page.validate() {
        Some(v) => v,
        None => return fail(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_threads(&p, after.as_deref(), limit)
    })
    .await
    {
        Ok(v) => res(StatusCode::OK, json!(v)),
        Err(e) => e,
    }
}
async fn human_messages<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    h: HeaderMap,
    home: String,
    host: String,
    grant: String,
    thread: Option<String>,
    page: HumanPage,
) -> Response {
    let (after, limit) = match page.validate() {
        Some(v) => v,
        None => return fail(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_messages(&p, thread.as_deref(), after.as_deref(), limit)
    })
    .await
    {
        Ok(v) => res(StatusCode::OK, json!(v)),
        Err(e) => e,
    }
}
async fn human_main_messages<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    Query(p): Query<HumanPage>,
) -> Response {
    human_messages(s, h, home, host, grant, None, p).await
}
async fn human_thread_messages<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, thread)): Path<(String, String, String, String)>,
    h: HeaderMap,
    Query(p): Query<HumanPage>,
) -> Response {
    human_messages(s, h, home, host, grant, Some(thread), p).await
}
async fn human_create_thread<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: HumanThreadBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_create_thread(&p, &b.title, &key)
    })
    .await
    {
        Ok(v) => res(StatusCode::OK, json!({"thread":v})),
        Err(e) => e,
    }
}
async fn human_send<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    s: Arc<App<S, A>>,
    h: HeaderMap,
    body: Body,
    home: String,
    host: String,
    grant: String,
    thread: Option<String>,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let b: HumanMessageBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_send(
            &p,
            thread.as_deref(),
            &b.body,
            b.reply_to_message_id.as_deref(),
            &key,
        )
    })
    .await
    {
        Ok(v) => res(StatusCode::OK, json!({"message":v})),
        Err(e) => e,
    }
}
async fn human_send_main<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant)): Path<(String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    human_send(s, h, b, home, host, grant, None).await
}
async fn human_send_thread<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, thread)): Path<(String, String, String, String)>,
    h: HeaderMap,
    b: Body,
) -> Response {
    human_send(s, h, b, home, host, grant, Some(thread)).await
}

async fn human_invite<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let b: HumanInviteBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !b.valid(&host) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let person = session(&s, &h).await?;
            let (membership, rt) = member(&s, &person, &host).await?;
            let (recipient_membership, _) = member(&s, &b.principal_id, &b.home_tenant_id).await?;
            let spec = pharos_server::guest_human::HumanInviteSpec {
                channel_id: channel,
                identity: HumanGuestIdentity {
                    home_tenant_id: b.home_tenant_id,
                    principal_id: b.principal_id,
                    membership_id: recipient_membership,
                },
                read: b.read,
                post: b.post,
                expires_at: b.expires_at,
                history_mode: b.history_mode,
            };
            rt.human_guest_invite(&actor(person, membership), &spec, &key)
                .map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(v)) => res(StatusCode::OK, json!({"invitation":human_invite_json(&v)})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
fn human_invite_json(v: &pharos_server::guest_human::HumanGuestInvite) -> Value {
    json!({"id":v.id,"channelId":v.channel_id,"homeTenantId":v.identity.home_tenant_id,"principalId":v.identity.principal_id,"read":v.read,"post":v.post,"expiresAt":v.expires_at,"historyMode":v.history_mode,"status":v.status})
}
fn human_grant_json(v: &pharos_server::guest_human::HumanGuestGrant) -> Value {
    json!({"id":v.id,"invitationId":v.invite_id,"channelId":v.channel_id,"homeTenantId":v.identity.home_tenant_id,"principalId":v.identity.principal_id,"read":v.read,"post":v.post,"expiresAt":v.expires_at,"historyMode":v.history_mode,"status":v.status,"epoch":v.epoch})
}
async fn human_accept<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let key = match mutation(&h, &s.origins) {
        Ok(v) => v.to_owned(),
        Err(e) => return e,
    };
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let person = session(&s, &h).await?;
            let rt = runtime(&s, &host)?;
            let invitation = rt.human_guest_invite_record(&id).map_err(map)?;
            let (membership, _) = member(&s, &person, &invitation.identity.home_tenant_id).await?;
            if person != invitation.identity.principal_id
                || membership != invitation.identity.membership_id
            {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            issuer_live(
                &s,
                &host,
                &invitation.issuer_principal_id,
                &invitation.issuer_membership_id,
            )
            .await?;
            rt.human_guest_accept(&invitation.identity, &id, &key)
                .map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(v)) => res(StatusCode::OK, json!({"grant":human_grant_json(&v)})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn human_revoke<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if let Err(e) = mutation(&h, &s.origins) {
        return e;
    }
    let b: HumanRevokeBody = match parse(&h, body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if b.epoch <= 0 {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        executor.block_on(async {
            let person = session(&s, &h).await?;
            let (membership, rt) = member(&s, &person, &host).await?;
            rt.human_guest_revoke(&actor(person, membership), &id, b.epoch)
                .map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(())) => res(StatusCode::OK, json!({"revoked":true})),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

async fn human_invite_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, channel, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let person = session(&s, &h).await?;
            let (membership, rt) = member(&s, &person, &host).await?;
            rt.human_guest_invite_by_key(&actor(person, membership), &channel, &key)
                .map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(Some(v))) => res(StatusCode::OK, json!({"invitation":human_invite_json(&v)})),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "notFound"),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn human_accept_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((host, id, key)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let result = tokio::task::spawn_blocking(move || -> Result<_, Response> {
        let ex = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        ex.block_on(async {
            let person = session(&s, &h).await?;
            let rt = runtime(&s, &host)?;
            let invite = rt.human_guest_invite_record(&id).map_err(map)?;
            let (membership, _) = member(&s, &person, &invite.identity.home_tenant_id).await?;
            if person != invite.identity.principal_id || membership != invite.identity.membership_id
            {
                return Err(fail(StatusCode::NOT_FOUND, "notFound"));
            }
            issuer_live(
                &s,
                &host,
                &invite.issuer_principal_id,
                &invite.issuer_membership_id,
            )
            .await?;
            rt.human_guest_accept_by_key(&invite.identity, &id, &key)
                .map_err(map)
        })
    })
    .await;
    match result {
        Ok(Ok(Some(v))) => res(StatusCode::OK, json!({"grant":human_grant_json(&v)})),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "notFound"),
        Ok(Err(e)) => e,
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}
async fn human_thread_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, key)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_thread_by_key(&p, &key)
    })
    .await
    {
        Ok(Some(v)) => res(StatusCode::OK, json!({"thread":v})),
        Ok(None) => fail(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => e,
    }
}
async fn human_message_receipt<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((home, host, grant, key)): Path<(String, String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !valid_key(&key) {
        return fail(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let a = match human_admit(&s, &h, &home, &host, &grant).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match human_guarded(s, h, home, host, grant, a.principal, move |rt, p| {
        rt.human_guest_message_by_key(&p, &key)
    })
    .await
    {
        Ok(Some(v)) => res(StatusCode::OK, json!({"message":v})),
        Ok(None) => fail(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => e,
    }
}
pub(super) fn routes<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
) -> Router<Arc<App<S, A>>> {
    Router::new()
        .route("/api/v1/human-guest-tenants/{home}/discovery", get(human_discovery::<S,A>))
      .route("/api/v1/tenants/{host}/channels/{channel}/human-guest-invitations",post(human_invite::<S,A>))
      .route("/api/v1/tenants/{host}/channels/{channel}/human-guest-invitations/requests/{key}",get(human_invite_receipt::<S,A>))
      .route("/api/v1/human-guest-invitations/{host}/{invite}/accept",post(human_accept::<S,A>))
      .route("/api/v1/human-guest-invitations/{host}/{invite}/acceptances/{key}",get(human_accept_receipt::<S,A>))
      .route("/api/v1/tenants/{host}/human-guest-grants/{grant}/revoke",post(human_revoke::<S,A>))
      .route("/api/v1/human-guest-tenants/{home}/hosts/{host}/grants/{grant}/threads",get(human_threads::<S,A>).post(human_create_thread::<S,A>))
      .route("/api/v1/human-guest-tenants/{home}/hosts/{host}/grants/{grant}/messages",get(human_main_messages::<S,A>).post(human_send_main::<S,A>))
      .route("/api/v1/human-guest-tenants/{home}/hosts/{host}/grants/{grant}/threads/{thread}/messages",get(human_thread_messages::<S,A>).post(human_send_thread::<S,A>))
      .route("/api/v1/human-guest-tenants/{home}/hosts/{host}/grants/{grant}/thread-requests/{key}",get(human_thread_receipt::<S,A>))
      .route("/api/v1/human-guest-tenants/{home}/hosts/{host}/grants/{grant}/message-requests/{key}",get(human_message_receipt::<S,A>))
}

async fn human_discovery<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path(home): Path<String>,
    h: HeaderMap,
    Query(query): Query<HumanPage>,
) -> Response {
    let (after, limit) = match query.validate() {
        Some(v) => v,
        None => return fail(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let person = match session(&s, &h).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (membership, home_rt) = match member(&s, &person, &home).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let identity = HumanGuestIdentity {
        home_tenant_id: home,
        principal_id: person,
        membership_id: membership,
    };
    let expected = identity.clone();
    let page = match tokio::task::spawn_blocking(move || {
        home_rt.human_guest_discovery_for_identity(&expected, after.as_deref(), limit)
    })
    .await
    {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return map(e),
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let next_cursor = page.next_cursor;
    let worker_s = s.clone();
    let worker_identity = identity.clone();
    let items = match tokio::task::spawn_blocking(move || -> Result<Vec<Value>, ()> {
        let ex = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| ())?;
        Ok(ex.block_on(async move {
    let mut items = Vec::new();
    for event in page.items {
        let rt = match runtime(&worker_s, &event.host_tenant_id) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if event.kind == "invited" {
            let invitation = match rt.human_guest_invite_record(&event.invite_id) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if invitation.identity != worker_identity
                || invitation.status != "pending"
                || issuer_live(
                    &worker_s,
                    &event.host_tenant_id,
                    &invitation.issuer_principal_id,
                    &invitation.issuer_membership_id,
                )
                .await
                .is_err()
            {
                continue;
            }
            items.push(json!({"hostTenantId":event.host_tenant_id,"invitation":human_invite_json(&invitation)}));
        } else if event.kind == "accepted" {
            let projected: pharos_server::guest_human::HumanGuestGrant =
                match serde_json::from_str(&event.payload) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
            let grant = match rt.human_guest_grant_record(&projected.id) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if grant.identity != worker_identity
                || issuer_live(
                    &worker_s,
                    &event.host_tenant_id,
                    &grant.issuer_principal_id,
                    &grant.issuer_membership_id,
                )
                .await
                .is_err()
            {
                continue;
            }
            let principal = HumanGuestPrincipal {
                identity: worker_identity.clone(),
                grant_id: grant.id.clone(),
                epoch: grant.epoch,
            };
            if rt.human_guest_validate(&principal).is_err() {
                continue;
            }
            items.push(
                json!({"hostTenantId":event.host_tenant_id,"grant":human_grant_json(&grant)}),
            );
        }
    }

            items
        }))
    }).await { Ok(Ok(v)) => v, _ => return fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable") };
    let (membership, _) = match member(&s, &identity.principal_id, &identity.home_tenant_id).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if membership != identity.membership_id {
        return fail(StatusCode::NOT_FOUND, "notFound");
    }
    res(
        StatusCode::OK,
        json!({"items":items,"nextCursor":next_cursor}),
    )
}
