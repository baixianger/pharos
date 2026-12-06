//! Explicit owner-only local mapping for a published opaque hosted Session.
//! Never mount this router without the Node owner bearer middleware.
#[path = "node_directory_files.rs"]
mod directory_files;

use crate::{node_hitl_grants::read_private_bytes, state::NodeState};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct VerifiedEnrollment {
    pub device_path: PathBuf,
    pub device_snapshot: Vec<u8>,
    pub server_origin: String,
    pub base: reqwest::Url,
    pub tenant_id: String,
    pub node_id: String,
    pub local_node_id: String,
    pub credential: String,
    pub signing_snapshot: Option<(PathBuf, Vec<u8>)>,
}
/// Validate a versioned private device binding against this daemon's local
/// identity and the server ID derived from its signing key.
pub fn load_enrollment(
    path: PathBuf,
    local_id: &str,
    derived_node_id: &str,
) -> Result<VerifiedEnrollment, &'static str> {
    let snapshot = read_private_bytes(&path)?;
    let v: serde_json::Value =
        serde_json::from_slice(&snapshot).map_err(|_| "invalid enrollment binding")?;
    let field = |key: &str| {
        v[key]
            .as_str()
            .filter(|x| valid(x))
            .ok_or("invalid enrollment binding")
    };
    if v["bindingVersion"] != 1
        || field("localNodeId")? != local_id
        || field("nodeId")? != derived_node_id
    {
        return Err("enrollment identity mismatch or legacy binding");
    }
    let base = reqwest::Url::parse(field("base")?).map_err(|_| "invalid enrollment URL")?;
    let local = matches!(base.host_str(), Some("127.0.0.1" | "::1" | "localhost"));
    if (!local && base.scheme() != "https")
        || !matches!(base.scheme(), "http" | "https")
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
        || base.path() != "/"
    {
        return Err("invalid enrollment URL");
    }
    let origin = reqwest::Url::parse(field("origin")?).map_err(|_| "invalid enrollment origin")?;
    if origin.origin() != base.origin()
        || origin.path() != "/"
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err("enrollment origin mismatch");
    }
    let server_origin = base.origin().ascii_serialization();
    let tenant_id = field("tenant")?.to_owned();
    let node_id = field("nodeId")?.to_owned();
    let local_node_id = field("localNodeId")?.to_owned();
    let credential = field("credential")?.to_owned();
    Ok(VerifiedEnrollment {
        device_path: path,
        device_snapshot: snapshot,
        server_origin,
        base,
        tenant_id,
        node_id,
        local_node_id,
        credential,
        signing_snapshot: None,
    })
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalMapping {
    version: u64,
    server_origin: String,
    tenant_id: String,
    server_node_id: String,
    local_node_id: String,
    session_ref: String,
    session_id: String,
    revision: u64,
    expires_at: u64,
    enabled: bool,
    allowed_operations: Vec<String>,
    name: String,
    provider_type: Option<String>,
    project_ref: Option<String>,
    channel_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveRequest {
    server_origin: String,
    tenant_id: String,
    server_node_id: String,
    session_ref: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveNodeRequest {
    server_origin: String,
    tenant_id: String,
    server_node_id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResolveNodeResponse { local_node_id: String }
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResolveResponse {
    local_node_id: String,
    session_id: String,
    revision: u64,
}
#[derive(Clone)]
struct Context {
    node: NodeState,
    map_dir: PathBuf,
    enrollment: VerifiedEnrollment,
    client: reqwest::Client,
}
fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}
fn failure(status: StatusCode) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(
            serde_json::json!({"error":{"code":if status==StatusCode::FORBIDDEN {"forbidden"} else if status==StatusCode::BAD_REQUEST {"invalidRequest"} else {"unavailable"}}}),
        ),
    )
}
pub fn owner_router(
    node: NodeState,
    map_dir: PathBuf,
    enrollment: VerifiedEnrollment,
) -> Result<Router, String> {
    directory_files::Directory::open(&map_dir).map_err(str::to_owned)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "cannot create directory verifier")?;
    Ok(Router::new()
        .route("/api/v1/node/directory/resolve", post(resolve))
        .layer(axum::middleware::from_fn(no_store))
        .with_state(Arc::new(Context {
            node,
            map_dir,
            enrollment,
            client,
        })))
}
/// The caller must enforce owner bearer and the configured browser-Origin policy:
/// native owner calls omit Origin only when no browser bridge is configured.
/// This route does not use or require a Session grant directory.
pub fn owner_node_router(node: NodeState, enrollment: VerifiedEnrollment) -> Result<Router, String> {
    if enrollment.signing_snapshot.is_none() { return Err("missing verified signing identity".into()); }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build().map_err(|_| "cannot create directory verifier")?;
    Ok(Router::new().route("/api/v1/node/directory/resolve-node", post(resolve_node))
        .layer(axum::middleware::from_fn(no_store))
        .with_state(Arc::new(Context { node, map_dir: PathBuf::new(), enrollment, client })))
}
/// Resolve the current enrollment on every request, including after pairing or revocation.
/// The caller must apply the same owner bearer and browser-Origin policy as owner_node_router.
pub fn owner_node_router_dynamic(node: NodeState, identity: crate::node_lan_authority::LanIdentity) -> Result<Router, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build().map_err(|_| "cannot create directory verifier")?;
    Ok(Router::new().route("/api/v1/node/directory/resolve-node", post(resolve_node_dynamic))
        .layer(axum::middleware::from_fn(no_store))
        .with_state(Arc::new(DynamicContext { node, identity, client })))
}
struct DynamicContext {
    node: NodeState,
    identity: crate::node_lan_authority::LanIdentity,
    client: reqwest::Client,
}
async fn resolve_node_dynamic(State(ctx): State<Arc<DynamicContext>>,
    request: Result<Json<ResolveNodeRequest>, axum::extract::rejection::JsonRejection>)
    -> Result<Json<ResolveNodeResponse>, (StatusCode, Json<serde_json::Value>)> {
    let enrollment = ctx.identity.snapshot().map_err(|_| failure(StatusCode::FORBIDDEN))?;
    let checked = Arc::new(Context { node: ctx.node.clone(), map_dir: PathBuf::new(), enrollment, client: ctx.client.clone() });
    resolve_node(State(checked), request).await
}
fn binding_current(b: &VerifiedEnrollment) -> bool {
    read_private_bytes(&b.device_path).ok().as_deref() == Some(b.device_snapshot.as_slice())
        && b.signing_snapshot.as_ref().is_none_or(|(path, snapshot)|
            read_private_bytes(path).ok().as_deref() == Some(snapshot.as_slice()))
}
async fn checked_context(ctx: &Context, origin: &str, tenant: &str, node: &str)
    -> Result<pharos_api::HostDescriptor, (StatusCode, Json<serde_json::Value>)> {
    let b = &ctx.enrollment;
    if origin != b.server_origin || tenant != b.tenant_id || node != b.node_id || !binding_current(b) {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let mut url = b.base.clone();
    url.path_segments_mut().map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?
        .clear().extend(["api", "v1", "tenants", &b.tenant_id, "nodes", "me"]);
    let response = ctx.client.get(url).bearer_auth(&b.credential).send().await
        .map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?;
    if response.status() == StatusCode::UNAUTHORIZED || response.status() == StatusCode::FORBIDDEN {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    if !response.status().is_success() { return Err(failure(StatusCode::SERVICE_UNAVAILABLE)); }
    let status: serde_json::Value = response.json().await.map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?;
    if status["status"] != "active" || status["nodeId"] != b.node_id || status["localNodeId"] != b.local_node_id {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let host = ctx.node.hosts.get_host(&b.local_node_id).map_err(|_| failure(StatusCode::FORBIDDEN))?;
    if !host.is_this_host || host.host_id != b.local_node_id || !binding_current(b) {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    Ok(host)
}
async fn resolve_node(State(ctx): State<Arc<Context>>,
    request: Result<Json<ResolveNodeRequest>, axum::extract::rejection::JsonRejection>)
    -> Result<Json<ResolveNodeResponse>, (StatusCode, Json<serde_json::Value>)> {
    let Json(req) = request.map_err(|_| failure(StatusCode::BAD_REQUEST))?;
    if [&req.server_origin, &req.tenant_id, &req.server_node_id].iter().any(|v| !valid(v)) {
        return Err(failure(StatusCode::BAD_REQUEST));
    }
    checked_context(&ctx, &req.server_origin, &req.tenant_id, &req.server_node_id).await?;
    Ok(Json(ResolveNodeResponse { local_node_id: ctx.enrollment.local_node_id.clone() }))
}
async fn no_store(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}
async fn resolve(
    State(ctx): State<Arc<Context>>,
    request: Result<Json<ResolveRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<ResolveResponse>, (StatusCode, Json<serde_json::Value>)> {
    let Json(req) = request.map_err(|_| failure(StatusCode::BAD_REQUEST))?;
    if [
        &req.server_origin,
        &req.tenant_id,
        &req.server_node_id,
        &req.session_ref,
    ]
    .iter()
    .any(|x| !valid(x))
    {
        return Err(failure(StatusCode::BAD_REQUEST));
    }
    let b = &ctx.enrollment;
    if req.server_origin != b.server_origin
        || req.tenant_id != b.tenant_id
        || req.server_node_id != b.node_id
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let directory = directory_files::Directory::open(&ctx.map_dir)
        .map_err(|_| failure(StatusCode::FORBIDDEN))?;
    let initial = directory
        .read(&req.session_ref)
        .map_err(|_| failure(StatusCode::FORBIDDEN))?;
    let mapping: LocalMapping =
        serde_json::from_slice(&initial).map_err(|_| failure(StatusCode::FORBIDDEN))?;
    let _metadata = (
        &mapping.name,
        &mapping.provider_type,
        &mapping.project_ref,
        &mapping.channel_ids,
    );
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?
        .as_secs();
    if mapping.version != 1
        || !mapping.enabled
        || mapping.expires_at <= now
        || mapping.revision == 0
        || mapping.revision > 9_007_199_254_740_991
        || mapping.allowed_operations != ["session.open"]
        || mapping.server_origin != b.server_origin
        || mapping.tenant_id != b.tenant_id
        || mapping.server_node_id != b.node_id
        || mapping.local_node_id != b.local_node_id
        || mapping.session_ref != req.session_ref
        || !valid(&mapping.session_id)
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let host = checked_context(&ctx, &req.server_origin, &req.tenant_id, &req.server_node_id).await?;
    let owned = ctx
        .node
        .sessions
        .list_sessions_for_machine(&host, pharos_session::ArchivedFilter::IncludeArchived)
        .await
        .map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?;
    if !owned
        .iter()
        .any(|s| s.session_id == mapping.session_id && s.machine_id == host.host_id)
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let actual = ctx
        .node
        .sessions
        .get_session(&mapping.session_id)
        .await
        .map_err(|e| {
            failure(
                if matches!(e, pharos_api::PharosApiError::SessionNotFound { .. }) {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                },
            )
        })?;
    if actual.session_id != mapping.session_id {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    if directory.read(&req.session_ref).ok().as_deref() != Some(initial.as_slice())
        || !binding_current(b)
        || SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE))?
            .as_secs()
            >= mapping.expires_at
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    Ok(Json(ResolveResponse {
        local_node_id: b.local_node_id.clone(),
        session_id: mapping.session_id,
        revision: mapping.revision,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use std::os::unix::fs::PermissionsExt;
    use tower::ServiceExt;
    fn write(path: &std::path::Path, value: &serde_json::Value) {
        std::fs::write(path, value.to_string()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[tokio::test]
    async fn distinct_server_and_local_ids_require_live_binding_and_private_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let remote = Router::new().route("/api/v1/tenants/tenant/nodes/me", axum::routing::get({
            let entered = entered.clone();
            let release = release.clone();
            move |headers: axum::http::HeaderMap| { let entered = entered.clone(); let release = release.clone(); async move {
                let auth = headers.get(axum::http::header::AUTHORIZATION);
                if auth.is_some_and(|v| v == "Bearer delayed-test") { entered.notify_one(); release.notified().await; }
                let local = if auth.is_some_and(|v| v == "Bearer remote-test") { "other-local" } else { "fake-host" };
                Json(serde_json::json!({"status":"active","nodeId":"ed25519:server-key","localNodeId":local}))
            }}
        }));
        let server = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
        let origin = format!("http://{addr}");
        let device_path = dir.path().join("device.json");
        let device = serde_json::json!({"bindingVersion":1,"base":format!("{origin}/"),"origin":origin,"tenant":"tenant","nodeId":"ed25519:server-key","localNodeId":"fake-host","credential":"synthetic"});
        write(&device_path, &device);
        let binding =
            load_enrollment(device_path.clone(), "fake-host", "ed25519:server-key").unwrap();
        assert!(load_enrollment(device_path.clone(), "wrong-local", "ed25519:server-key").is_err());
        assert!(load_enrollment(device_path.clone(), "fake-host", "ed25519:wrong-key").is_err());
        let mut wrong_origin = device.clone();
        wrong_origin["origin"] = serde_json::json!("https://different.example/");
        write(&device_path, &wrong_origin);
        assert!(load_enrollment(device_path.clone(), "fake-host", "ed25519:server-key").is_err());
        wrong_origin.as_object_mut().unwrap().remove("origin");
        write(&device_path, &wrong_origin);
        assert!(load_enrollment(device_path.clone(), "fake-host", "ed25519:server-key").is_err());
        let mut legacy = device.clone();
        legacy.as_object_mut().unwrap().remove("localNodeId");
        write(&device_path, &legacy);
        assert!(load_enrollment(device_path.clone(), "fake-host", "ed25519:server-key").is_err());
        write(&device_path, &device);
        let node_dir = dir.path().join("node");
        std::fs::create_dir(&node_dir).unwrap();
        let identity=serde_json::from_value(serde_json::json!({"deviceId":"fake-host","displayName":"Synthetic","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]})).unwrap();
        let mut node = crate::build_node_state(crate::NodeOptions {
            data_dir: node_dir,
            identity,
            session_adapter: crate::SessionAdapterChoice::None,
        })
        .unwrap();
        node.sessions = Arc::new(crate::services::FakeSessionService::new(
            node.events.clone(),
        ));
        let map_dir = dir.path().join("maps");
        std::fs::create_dir(&map_dir).unwrap();
        std::fs::set_permissions(&map_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let map_path = map_dir.join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let mut map = serde_json::json!({"version":1,"serverOrigin":origin,"tenantId":"tenant","serverNodeId":"ed25519:server-key","localNodeId":"fake-host","sessionRef":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","sessionId":"fake-session-1","revision":7,"expiresAt":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+300,"enabled":true,"allowedOperations":["session.open"],"name":"Synthetic","providerType":null,"projectRef":null,"channelIds":[]});
        write(&map_path, &map);
        let second_ref = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let mut second_map = map.clone();
        second_map["sessionRef"] = serde_json::json!(second_ref);
        second_map["revision"] = serde_json::json!(3);
        let second_path = map_dir.join(second_ref);
        write(&second_path, &second_map);
        let mut delayed_binding = binding.clone();
        delayed_binding.credential = "delayed-test".into();
        let delayed_app = owner_router(node.clone(), map_dir.clone(), delayed_binding).unwrap();
        let app = owner_router(node, map_dir, binding).unwrap();
        let second_body = serde_json::json!({"serverOrigin":origin,"tenantId":"tenant","serverNodeId":"ed25519:server-key","sessionRef":second_ref});
        let second_request = || {
            Request::post("/api/v1/node/directory/resolve")
                .header("content-type", "application/json")
                .body(Body::from(second_body.to_string()))
                .unwrap()
        };
        assert_eq!(
            app.clone()
                .oneshot(second_request())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let body = serde_json::json!({"serverOrigin":origin,"tenantId":"tenant","serverNodeId":"ed25519:server-key","sessionRef":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"});
        let request = || {
            Request::post("/api/v1/node/directory/resolve")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let response = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            result,
            serde_json::json!({"localNodeId":"fake-host","sessionId":"fake-session-1","revision":7})
        );
        let pending = tokio::spawn(delayed_app.oneshot(request()));
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        map["enabled"] = serde_json::json!(false);
        write(&map_path, &map);
        release.notify_one();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), pending)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.clone()
                .oneshot(second_request())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        map["enabled"] = serde_json::json!(true);
        write(&map_path, &map);
        map["revision"] = serde_json::json!(9_007_199_254_740_992_u64);
        write(&map_path, &map);
        let denied = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            denied
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );
        map["revision"] = serde_json::json!(7);
        map["enabled"] = serde_json::json!(false);
        write(&map_path, &map);
        assert_eq!(
            app.clone().oneshot(request()).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.clone()
                .oneshot(second_request())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        map["enabled"] = serde_json::json!(true);
        write(&map_path, &map);
        // A GET-able fake session owned by another machine must not resolve.
        let remote_device_path = dir.path().join("remote-device.json");
        let mut remote_device = device.clone();
        remote_device["localNodeId"] = serde_json::json!("other-local");
        remote_device["credential"] = serde_json::json!("remote-test");
        write(&remote_device_path, &remote_device);
        let remote_binding =
            load_enrollment(remote_device_path, "other-local", "ed25519:server-key").unwrap();
        let remote_dir = dir.path().join("remote-node");
        std::fs::create_dir(&remote_dir).unwrap();
        let remote_identity=serde_json::from_value(serde_json::json!({"deviceId":"other-local","displayName":"Synthetic","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]})).unwrap();
        let mut other = crate::build_node_state(crate::NodeOptions {
            data_dir: remote_dir,
            identity: remote_identity,
            session_adapter: crate::SessionAdapterChoice::None,
        })
        .unwrap();
        other.sessions = Arc::new(crate::services::FakeSessionService::new(
            other.events.clone(),
        ));
        let remote_maps = dir.path().join("remote-maps");
        std::fs::create_dir(&remote_maps).unwrap();
        std::fs::set_permissions(&remote_maps, std::fs::Permissions::from_mode(0o700)).unwrap();
        let remote_map = remote_maps.join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        map["localNodeId"] = serde_json::json!("other-local");
        write(&remote_map, &map);
        let remote_app = owner_router(other, remote_maps, remote_binding).unwrap();
        assert_eq!(
            remote_app.oneshot(request()).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        server.abort();
        assert_eq!(
            app.oneshot(request()).await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
