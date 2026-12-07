//! Shared HTTP admission for collaboration writes; adapters own live authority.
use super::*;
use async_trait::async_trait;
use pharos_server::business::{BusinessError, BusinessLedger, BusinessScope};

#[async_trait]
pub(super) trait WriteTenant: Send + Sync {
    async fn task(&self, thread: &str) -> Result<Value, Response>;
    async fn tasks(&self, channel: &str, state: Option<&str>, before: Option<&str>, limit: u32) -> Result<Value, Response>;
    async fn create_task(
        &self,
        key: &str,
        thread: &str,
        objective: &str,
        policy: &str,
    ) -> Result<Value, Response>;
    async fn channels(&self) -> Result<Value, Response>;
    async fn threads(&self, channel: &str) -> Result<Value, Response>;
    async fn messages(&self, thread: &str, page: ThreadPage) -> Result<Value, Response>;
    async fn channel(&self, key: &str, name: &str) -> Result<Value, Response>;
    async fn thread(&self, key: &str, channel: &str, title: &str, root: Option<&str>) -> Result<Value, Response>;
    async fn message(&self, key: &str, thread: &str, body: &str, reply: Option<&str>) -> Result<Value, Response>;
}
#[async_trait]
pub(super) trait WriteBackend: Send + Sync {
    async fn authorize(
        &self,
        headers: &HeaderMap,
        tenant: &str,
        capability: Option<&str>,
    ) -> Result<Box<dyn WriteTenant>, Response>;
}
struct WriteState {
    backend: Arc<dyn WriteBackend>,
    origins: HashSet<String>,
}
pub(super) fn routes<B: WriteBackend + 'static>(
    backend: Arc<B>,
    origins: HashSet<String>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/tasks/{thread}",
            get(task).post(create_task),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/tasks",
            get(tasks),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels",
            get(channels).post(channel),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/threads",
            get(threads).post(thread),
        )
        .route(
            "/api/v1/tenants/{tenant}/threads/{thread}/messages",
            get(messages).post(message),
        )
        .with_state(Arc::new(WriteState { backend, origins }))
}
async fn parse_write<'a>(
    headers: &'a HeaderMap,
    origins: &HashSet<String>,
    body_value: Body,
    field: &str,
) -> Result<(&'a str, String), Response> {
    if !origin(headers, origins) {
        return Err(err(StatusCode::FORBIDDEN, "forbidden"));
    }
    let key = key(headers).ok_or_else(|| err(StatusCode::BAD_REQUEST, "invalidRequest"))?;
    let value = body(headers, body_value).await?;
    let text = text(&value, field)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "invalidRequest"))?
        .to_owned();
    Ok((key, text))
}
async fn task(
    State(s): State<Arc<WriteState>>,
    Path((tenant, thread)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.read"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    match target.task(&thread).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn tasks(
    State(s): State<Arc<WriteState>>,
    Path((tenant, channel)): Path<(String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.read"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    let limit = match query.get("limit").map(|v| v.parse::<u32>()).transpose() { Ok(v) => v.unwrap_or(100), Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest") };
    match target.tasks(&channel, query.get("state").map(String::as_str), query.get("before").map(String::as_str), limit).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn create_task(
    State(s): State<Arc<WriteState>>,
    Path((tenant, thread)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Body,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("task.create"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !origin(&headers, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let key = match key(&headers) {
        Some(k) => k,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let value = match body(&headers, payload).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if serde_json::from_value::<pharos_api::hosted::CreateTask>(value.clone()).is_err() {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let objective = match text(&value, "objective") {
        Some(x) => x,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let policy = match text(&value, "reviewPolicy") {
        Some(x) => x,
        None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    match target.create_task(key, &thread, objective, policy).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn channels(
    State(s): State<Arc<WriteState>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.read"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    match target.channels().await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn threads(
    State(s): State<Arc<WriteState>>,
    Path((tenant, channel)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.read"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    match target.threads(&channel).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadPage {
    before: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
    window: Option<String>,
}
async fn messages(
    State(s): State<Arc<WriteState>>,
    Path((tenant, thread)): Path<(String, String)>,
    axum::extract::Query(page): axum::extract::Query<ThreadPage>,
    headers: HeaderMap,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.read"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    match target.messages(&thread, page).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn channel(
    State(s): State<Arc<WriteState>>,
    Path(tenant): Path<String>,
    headers: HeaderMap,
    payload: Body,
) -> Response {
    let target = match s.backend.authorize(&headers, &tenant, None).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let (key, name) = match parse_write(&headers, &s.origins, payload, "name").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    match target.channel(key, &name).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn thread(
    State(s): State<Arc<WriteState>>,
    Path((tenant, channel)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Body,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.post"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !origin(&headers, &s.origins) { return err(StatusCode::FORBIDDEN, "forbidden"); }
    let Some(key)=key(&headers) else { return err(StatusCode::BAD_REQUEST, "invalidRequest"); };
    let value=match body(&headers,payload).await {Ok(v)=>v,Err(e)=>return e};
    let Some(title)=text(&value,"title") else {return err(StatusCode::BAD_REQUEST,"invalidRequest")};
    let root=match value.get("rootMessageId") {None|Some(Value::Null)=>None,Some(Value::String(x)) if !x.is_empty()&&x.len()<=256&&!x.chars().any(char::is_control)=>Some(x.as_str()),_=>return err(StatusCode::BAD_REQUEST,"invalidRequest")};
    if value.as_object().is_none_or(|o|o.keys().any(|k|k!="title"&&k!="rootMessageId")){return err(StatusCode::BAD_REQUEST,"invalidRequest")}
    match target.thread(key, &channel, title, root).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
async fn message(
    State(s): State<Arc<WriteState>>,
    Path((tenant, thread)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Body,
) -> Response {
    let target = match s
        .backend
        .authorize(&headers, &tenant, Some("channel.post"))
        .await
    {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !origin(&headers, &s.origins) { return err(StatusCode::FORBIDDEN, "forbidden"); }
    let Some(key)=key(&headers) else { return err(StatusCode::BAD_REQUEST, "invalidRequest"); };
    let value=match body(&headers,payload).await {Ok(v)=>v,Err(e)=>return e};
    let Some(text)=text(&value,"body") else {return err(StatusCode::BAD_REQUEST,"invalidRequest")};
    let reply=match value.get("replyToMessageId") {None|Some(Value::Null)=>None,Some(Value::String(x)) if !x.is_empty()&&x.len()<=256&&!x.chars().any(char::is_control)=>Some(x.as_str()),_=>return err(StatusCode::BAD_REQUEST,"invalidRequest")};
    if value.as_object().is_none_or(|o|o.keys().any(|k|k!="body"&&k!="replyToMessageId"&&k!="targetMemberIds")){return err(StatusCode::BAD_REQUEST,"invalidRequest")}
    match value.get("targetMemberIds") {
        None => (),
        Some(Value::Array(ids)) if ids.iter().all(Value::is_string) => {
            if !ids.is_empty() { return err(StatusCode::NOT_IMPLEMENTED,"unsupportedOperation"); }
        }
        _ => return err(StatusCode::BAD_REQUEST,"invalidRequest"),
    }
    match target.message(key, &thread, text, reply).await {
        Ok(value) => success(value),
        Err(e) => e,
    }
}
pub(super) struct LocalWrites<S, A> {
    pub(super) app: Arc<App<S, A>>,
    pub(super) ledger: BusinessLedger,
    pub(super) authority: pharos_server::identity::LocalSessionAuthority,
}
#[async_trait]
impl<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static> WriteBackend
    for LocalWrites<S, A>
{
    async fn authorize(
        &self,
        headers: &HeaderMap,
        tenant: &str,
        capability: Option<&str>,
    ) -> Result<Box<dyn WriteTenant>, Response> {
        let (actor, runtime) = user(&self.app, headers, tenant, capability).await?;
        if actor.kind == ChatActorKind::Agent {
            let capability = capability.ok_or_else(|| err(StatusCode::FORBIDDEN, "forbidden"))?;
            let mut values = headers.get_all(header::AUTHORIZATION).iter();
            let token = match (values.next(), values.next()) {
                (Some(v), None) => v.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")),
                _ => None,
            }
            .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
            let registry = pharos_server::agents::Registry::open(&runtime)
                .map_err(|_| err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
            let proof = registry
                .credential_proof(token, capability)
                .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
            let scope = self
                .ledger
                .bind_local_agent(runtime, proof)
                .map_err(business_error)?;
            return Ok(Box::new(LedgerTenant { scope }));
        }
        let proof = self
            .authority
            .authenticate(headers)
            .await
            .map_err(|_| err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
            .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
        let scope = self
            .ledger
            .bind_local(runtime, actor, proof)
            .map_err(business_error)?;
        Ok(Box::new(LedgerTenant { scope }))
    }
}
struct LedgerTenant {
    scope: BusinessScope,
}
fn business_error(error: BusinessError) -> Response {
    match error {
        BusinessError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        BusinessError::Denied | BusinessError::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        BusinessError::Conflict => err(StatusCode::CONFLICT, "conflict"),
        BusinessError::UnknownCommit => err(StatusCode::SERVICE_UNAVAILABLE, "uncertain"),
        BusinessError::Unavailable | BusinessError::MissingCapability => {
            err(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}
#[async_trait]
impl WriteTenant for LedgerTenant {
    async fn task(&self, thread: &str) -> Result<Value, Response> {
        self.scope
            .task(thread)
            .await
            .map(task_json)
            .map_err(business_error)
    }
    async fn tasks(&self, channel: &str, state: Option<&str>, before: Option<&str>, limit: u32) -> Result<Value, Response> {
        let rows = self.scope.tasks_page(channel, state, before, limit).await.map_err(business_error)?;
        let cursor = if rows.len() == limit as usize { rows.last().map(|t| t.thread_id.clone()) } else { None };
        Ok(json!({"tasks":rows.into_iter().map(task_json).collect::<Vec<_>>(),"nextCursor":cursor}))
    }
    async fn create_task(
        &self,
        key: &str,
        thread: &str,
        objective: &str,
        policy: &str,
    ) -> Result<Value, Response> {
        self.scope
            .create_task(key, thread, objective, policy)
            .await
            .map(task_json)
            .map_err(business_error)
    }

    async fn channels(&self) -> Result<Value, Response> {
        let rows = self.scope.channels().await.map_err(business_error)?;
        Ok(
            json!({"channels":rows.into_iter().map(|x|json!({"id":x.id,"name":x.name})).collect::<Vec<_>>()}),
        )
    }
    async fn threads(&self, channel: &str) -> Result<Value, Response> {
        let rows = self.scope.threads(channel).await.map_err(business_error)?;
        Ok(
            json!({"threads":rows.into_iter().map(|x|json!({"id":x.id,"channelId":x.channel_id,"title":x.title,"rootMessageId":x.root_message_id})).collect::<Vec<_>>()}),
        )
    }
    async fn messages(&self, thread: &str, page: ThreadPage) -> Result<Value, Response> {
        if page.before.is_none()
            && page.after.is_none()
            && page.limit.is_none()
            && page.window.is_none()
        {
            let rows = self.scope.messages(thread).await.map_err(business_error)?;
            return Ok(json!({"messages":named_messages(&self.scope,rows).await}));
        }
        let limit = page.limit.unwrap_or(50);
        if !(1..=100).contains(&limit)
            || (page.before.is_some() && page.after.is_some())
            || page.window.as_deref().is_some_and(|x| x != "latest")
            || (page.window.is_some() && page.after.is_some())
            || page
                .before
                .as_ref()
                .or(page.after.as_ref())
                .is_some_and(|x| x.is_empty() || x.len() > 256 || x.chars().any(char::is_control))
        {
            return Err(err(StatusCode::BAD_REQUEST, "invalidRequest"));
        }
        let latest = page.after.is_none();
        let rows = self
            .scope
            .thread_page(thread, page.before.as_deref(), page.after.as_deref(), limit)
            .await
            .map_err(business_error)?;
        let cursor = if rows.len() == limit as usize {
            if latest { rows.first() } else { rows.last() }.map(|x| x.id.clone())
        } else {
            None
        };
        let messages = named_messages(&self.scope,rows).await;
        Ok(if latest {
            json!({"messages":messages,"previousCursor":cursor})
        } else {
            json!({"messages":messages,"nextCursor":cursor})
        })
    }
    async fn channel(&self, key: &str, name: &str) -> Result<Value, Response> {
        let x = self
            .scope
            .create_channel(key, name)
            .await
            .map_err(business_error)?;
        Ok(json!({"id":x.id,"name":x.name}))
    }
    async fn thread(&self, key: &str, channel: &str, title: &str, root: Option<&str>) -> Result<Value, Response> {
        let x = match root {Some(root)=>self.scope.create_rooted_thread(key,channel,title,root).await, None=>self.scope.create_thread(key,channel,title).await}.map_err(business_error)?;
        Ok(json!({"id":x.id,"channelId":x.channel_id,"title":x.title,"rootMessageId":x.root_message_id}))
    }
    async fn message(&self, key: &str, thread: &str, body: &str, reply: Option<&str>) -> Result<Value, Response> {
        let row=self.scope.send_thread_reply(key, thread, body, reply).await.map_err(business_error)?;
        Ok(named_messages(&self.scope,vec![row]).await.remove(0))
    }
}
fn message_json(x: pharos_server::business::BusinessMessage) -> Value {
    json!({"id":x.id,"threadId":x.thread_id,"author":{"kind":x.author.kind,"actorId":x.author.actor_id,"ownerPrincipalId":x.author.owner_principal_id,"sessionRef":x.author.session_ref,"origin":x.author.origin,"homeTenantId":x.author.home_tenant_id},"body":x.body,"replyToMessageId":x.reply_to_message_id,"createdAtMs":x.created_at_ms})
}
async fn named_messages(scope:&BusinessScope, rows:Vec<pharos_server::business::BusinessMessage>)->Vec<Value> {
    let ids=rows.iter().map(|m|m.id.clone()).collect::<Vec<_>>();
    let names=scope.message_author_names(&ids).await.unwrap_or_default();
    rows.into_iter().map(|m|{let name=names.get(&m.id);let mut v=message_json(m);if let Some(name)=name {v["author"]["displayName"]=json!(name)}v}).collect()
}
pub(super) struct PgWrites {
    pub(super) authority: pharos_server::identity::PgSessionAuthority,
    pub(super) ledger: BusinessLedger,
}
#[async_trait]
impl WriteBackend for PgWrites {
    async fn authorize(
        &self,
        headers: &HeaderMap,
        tenant: &str,
        _capability: Option<&str>,
    ) -> Result<Box<dyn WriteTenant>, Response> {
        if headers
            .get(header::AUTHORIZATION)
            .and_then(|x| x.to_str().ok())
            .is_some_and(|x| x.starts_with("Bearer pha1_"))
        {
            return Err(err(StatusCode::FORBIDDEN, "forbidden"));
        }
        let proof = self
            .authority
            .authenticate(headers)
            .await
            .map_err(|code| match code {
                StatusCode::BAD_REQUEST => err(code, "invalidRequest"),
                _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            })?
            .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "unauthorized"))?;
        let tenant =
            TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
        let scope = self
            .ledger
            .bind_postgres(&tenant, proof)
            .await
            .map_err(|e| match e {
                BusinessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
                other => business_error(other),
            })?;
        Ok(Box::new(LedgerTenant { scope }))
    }
}
