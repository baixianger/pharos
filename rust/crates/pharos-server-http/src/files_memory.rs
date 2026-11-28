//! Authenticated HTTP surface for non-guest Channel files, versions,
//! short-lived signed download URLs, and Channel memories.
//!
//! Design: ADR-0014 & ADR-0005 (revision).

use crate::server_identity::{
    ReadError,
    tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use pharos_server::{
    TenantId, TenantRuntime,
    collaboration::{ChatActor, ChatActorKind},
    files_memory::{
        ChannelFileRecord, ChannelMemoryRecord, CreateMemoryRequest, DEFAULT_SIGNED_URL_TTL_MS,
        FilesConfig, FilesMemoryError, FilesStore, actor_kind_str,
    },
    tenant_access::{AccessError, MembershipAuthority},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

struct App<S, A> {
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    config: FilesConfig,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn response(status: StatusCode, v: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

fn err(status: StatusCode, code: &str) -> Response {
    response(status, json!({"error":{"code":code}}))
}

fn map_error(e: FilesMemoryError) -> Response {
    match e {
        FilesMemoryError::Invalid(_) => err(StatusCode::BAD_REQUEST, "invalidRequest"),
        FilesMemoryError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
        FilesMemoryError::NotFound => err(StatusCode::NOT_FOUND, "notFound"),
        FilesMemoryError::Conflict => err(StatusCode::CONFLICT, "conflict"),
        FilesMemoryError::Unavailable => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn origin(h: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let mut v = h.get_all(header::ORIGIN).iter();
    matches!((v.next(), v.next()), (Some(x), None) if x.to_str().ok().is_some_and(|s| allowed.contains(s)))
}

async fn actor_and_runtime<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    s: &App<S, A>,
    h: &HeaderMap,
    tenant: &str,
    capability: &str,
) -> Result<(ChatActor, TenantRuntime), Response> {
    let is_agent = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer pha1_"));
    if is_agent {
        let (actor, runtime, caps) = crate::agents::resolve_live_agent(h, tenant, &s.bridge)
            .await
            .map_err(|code| match code {
                StatusCode::UNAUTHORIZED => err(code, "unauthorized"),
                StatusCode::FORBIDDEN => err(code, "forbidden"),
                _ => err(code, "unavailable"),
            })?;
        if !caps.iter().any(|c| c == capability) {
            return Err(err(StatusCode::FORBIDDEN, "forbidden"));
        }
        return Ok((actor, runtime));
    }

    let p = s
        .bridge
        .sessions
        .authenticate(h)
        .await
        .map_err(|e| match e {
            ReadError::Unauthenticated => err(StatusCode::UNAUTHORIZED, "unauthorized"),
            ReadError::Invalid => err(StatusCode::BAD_REQUEST, "invalidRequest"),
            ReadError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let tid = TenantId::parse(tenant).map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    let (_, rt) = s
        .bridge
        .tenants
        .resolve(&p.id, &tid)
        .await
        .map_err(|e| match e {
            AccessError::Denied => err(StatusCode::FORBIDDEN, "forbidden"),
            _ => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        })?;
    let membership = s
        .bridge
        .tenants
        .membership_id(&p.id, &tid)
        .await
        .map_err(|_| err(StatusCode::FORBIDDEN, "forbidden"))?;
    Ok((
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: p.id.clone(),
            owner_principal_id: p.id,
            membership_instance: membership,
            session_ref: None,
        },
        rt,
    ))
}

pub fn files_memory_router<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    bridge: Arc<IdentityTenantBridge<S, A>>,
    origins: HashSet<String>,
    config: FilesConfig,
) -> Router {
    let state = Arc::new(App {
        bridge,
        origins,
        config,
    });
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/files",
            get(list_files::<S, A>).post(upload_file::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/files/{fileId}/versions",
            get(list_file_versions::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/files/{fileId}/download-url",
            post(mint_download_url::<S, A>),
        )
        .route(
            "/api/v1/files/signed/{token}",
            get(download_signed_file::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/files/{fileId}",
            delete(delete_file::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/memories",
            get(list_memories::<S, A>).post(create_memory::<S, A>),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/memories/{memoryId}",
            delete(revoke_memory::<S, A>),
        )
        .with_state(state)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JsonUploadRequest {
    name: String,
    content_type: String,
    content_base64: String,
}

async fn upload_file<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.post").await {
        Ok(x) => x,
        Err(e) => return e,
    };

    let raw_ct = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let base_ct = raw_ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let max_http_bytes = usize::try_from(
        s.config
            .max_file_bytes
            .saturating_mul(2)
            .saturating_add(32 * 1024),
    )
    .unwrap_or(usize::MAX);
    let raw_bytes = match to_bytes(body, max_http_bytes).await {
        Ok(b) => b,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };

    let (name, content_type, data) = if base_ct == "application/json" {
        let parsed: JsonUploadRequest = match serde_json::from_slice(&raw_bytes) {
            Ok(v) => v,
            Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        };
        let decoded = match base64_decode(&parsed.content_base64) {
            Some(b) => b,
            None => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        };
        (parsed.name, parsed.content_type, decoded)
    } else {
        let mut names = h.get_all("x-pharos-file-name").iter();
        let file_name = match (names.next(), names.next()) {
            (Some(v), None) => match v.to_str() {
                Ok(s) => s.to_owned(),
                Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
            },
            _ => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        };
        if raw_ct.is_empty() {
            return err(StatusCode::BAD_REQUEST, "invalidRequest");
        }
        (file_name, raw_ct.to_owned(), raw_bytes.to_vec())
    };

    let config = s.config.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        rt.upload_channel_file(&config, &actor, &channel, &name, &content_type, &data, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(record)) => response(StatusCode::OK, json!({ "file": file_json(&record) })),
    }
}

async fn list_files<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.read").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let config = s.config.clone();
    let res = tokio::task::spawn_blocking(move || {
        rt.list_channel_files(&config, &actor, &channel)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(files)) => {
            let items: Vec<_> = files.iter().map(file_json).collect();
            response(StatusCode::OK, json!({ "files": items }))
        }
    }
}

async fn list_file_versions<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, file_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.read").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let config = s.config.clone();
    let res = tokio::task::spawn_blocking(move || {
        rt.list_channel_file_versions(&config, &actor, &channel, &file_id)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(versions)) => {
            let items: Vec<_> = versions.iter().map(file_json).collect();
            response(StatusCode::OK, json!({ "versions": items }))
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MintDownloadUrlRequest {
    version: Option<i64>,
    ttl_seconds: Option<i64>,
}

async fn mint_download_url<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, file_id)): Path<(String, String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.read").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let raw = match to_bytes(body, 4096).await {
        Ok(b) => b,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let parsed: MintDownloadUrlRequest = if raw.is_empty() {
        MintDownloadUrlRequest::default()
    } else {
        if h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(str::trim)
            != Some("application/json")
        {
            return err(StatusCode::BAD_REQUEST, "invalidRequest");
        }
        match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        }
    };
    let ttl_ms = match parsed.ttl_seconds {
        Some(secs) if (1..=3600).contains(&secs) => secs * 1000,
        Some(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
        None => DEFAULT_SIGNED_URL_TTL_MS,
    };

    let config = s.config.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        rt.mint_channel_file_download_token(
            &config,
            &actor,
            &channel,
            &file_id,
            parsed.version,
            ts,
            ttl_ms,
        )
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(signed)) => response(
            StatusCode::OK,
            json!({
                "token": signed.token,
                "url": format!("/api/v1/files/signed/{}", signed.token),
                "fileId": signed.file_id,
                "version": signed.version,
                "expiresAt": signed.expires_at,
            }),
        ),
    }
}

async fn download_signed_file<
    S: SessionAuthenticator,
    A: MembershipAuthority + Send + Sync + 'static,
>(
    State(s): State<Arc<App<S, A>>>,
    Path(token): Path<String>,
) -> Response {
    let ts = now_ms();
    let claims = match FilesStore::new(s.config.clone()).verify_token(&token, ts) {
        Ok(c) => c,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let tid = match TenantId::parse(&claims.tenant_id) {
        Ok(t) => t,
        Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
    };
    let (_, rt) = match s.bridge.tenants.authentication_runtime(&tid) {
        Ok(x) => x,
        Err(AccessError::Denied) => return err(StatusCode::FORBIDDEN, "forbidden"),
        Err(AccessError::Unavailable) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };

    // Re-check live tenant membership for the token's actor before reading bytes.
    match claims.actor_kind.as_str() {
        "user" => match s.bridge.tenants.resolve(&claims.actor_id, &tid).await {
            Ok(_) => {}
            Err(AccessError::Denied) => return err(StatusCode::FORBIDDEN, "forbidden"),
            Err(AccessError::Unavailable) => {
                return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
            }
        },
        "agent" => {
            let registry = match pharos_server::agents::Registry::open(&rt) {
                Ok(r) => r,
                Err(_) => return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            };
            let candidate = match registry.candidate_by_id(&claims.actor_id) {
                Ok(c) => c,
                Err(_) => return err(StatusCode::FORBIDDEN, "forbidden"),
            };
            match s.bridge.tenants.membership_id(&candidate.owner, &tid).await {
                Ok(m) if m == candidate.membership => {}
                Ok(_) | Err(AccessError::Denied) => return err(StatusCode::FORBIDDEN, "forbidden"),
                Err(AccessError::Unavailable) => {
                    return err(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
                }
            }
        }
        _ => return err(StatusCode::FORBIDDEN, "forbidden"),
    }

    let config = s.config.clone();
    let res = tokio::task::spawn_blocking(move || {
        rt.verify_channel_file_download(&config, &token, ts)
    })
    .await;

    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(dl)) => {
            let mut headers = HeaderMap::new();
            let ct = HeaderValue::from_str(&dl.record.content_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
            headers.insert(header::CONTENT_TYPE, ct);
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(
                header::HeaderName::from_static("x-content-type-options"),
                HeaderValue::from_static("nosniff"),
            );
            let safe_name = dl.record.name.replace('"', "_");
            if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\""))
            {
                headers.insert(header::CONTENT_DISPOSITION, cd);
            }
            (StatusCode::OK, headers, dl.bytes).into_response()
        }
    }
}

async fn delete_file<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, file_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.post").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let config = s.config.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        rt.delete_channel_file(&config, &actor, &channel, &file_id, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(deleted)) => response(StatusCode::OK, serde_json::to_value(deleted).unwrap()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateChannelMemoryHttp {
    memory_id: Option<String>,
    scope: String,
    #[serde(default)]
    source_message_ids: Vec<String>,
    #[serde(default)]
    source_file_ids: Vec<String>,
    inline_summary: String,
    body: String,
    expires_at: Option<i64>,
}

async fn create_memory<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.post").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        != Some("application/json")
    {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let raw = match to_bytes(body, 256 * 1024).await {
        Ok(b) => b,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let req: CreateChannelMemoryHttp = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    let config = s.config.clone();
    let ts = now_ms();
    let author_kind = actor_kind_str(actor.kind).to_owned();
    let author_id = actor.actor_id.clone();
    let create_req = CreateMemoryRequest {
        tenant_id: rt.id().as_str().to_owned(),
        channel_id: channel.clone(),
        memory_id: req.memory_id,
        scope: req.scope,
        source_message_ids: req.source_message_ids,
        source_file_ids: req.source_file_ids,
        author_kind,
        author_id,
        inline_summary: req.inline_summary,
        body: req.body,
        expires_at: req.expires_at,
        now_ms: ts,
    };
    let res = tokio::task::spawn_blocking(move || {
        rt.create_channel_memory(&config, &actor, &channel, create_req)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(mem)) => response(StatusCode::OK, json!({ "memory": memory_json(&mem) })),
    }
}

async fn list_memories<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.read").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let config = s.config.clone();
    let ts = now_ms();
    let res = tokio::task::spawn_blocking(move || {
        rt.list_channel_memories(&config, &actor, &channel, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(memories)) => {
            let items: Vec<_> = memories.iter().map(memory_json).collect();
            response(StatusCode::OK, json!({ "memories": items }))
        }
    }
}

async fn revoke_memory<S: SessionAuthenticator, A: MembershipAuthority + Send + Sync + 'static>(
    State(s): State<Arc<App<S, A>>>,
    Path((tenant, channel, memory_id)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    if !origin(&h, &s.origins) {
        return err(StatusCode::FORBIDDEN, "forbidden");
    }
    let (actor, rt) = match actor_and_runtime(&s, &h, &tenant, "channel.post").await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let config = s.config.clone();
    let ts = now_ms();
    let mid = memory_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        rt.revoke_channel_memory(&config, &actor, &channel, &mid, ts)
    })
    .await;
    match res {
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        Ok(Err(e)) => map_error(e),
        Ok(Ok(revoked_versions)) => response(
            StatusCode::OK,
            json!({ "memoryId": memory_id, "revokedVersions": revoked_versions }),
        ),
    }
}

fn file_json(f: &ChannelFileRecord) -> Value {
    json!({
        "fileId": f.file_id,
        "channelId": f.channel_id,
        "name": f.name,
        "version": f.version,
        "blobId": f.blob_id,
        "sizeBytes": f.size_bytes,
        "contentType": f.content_type,
        "sha256": f.sha256,
        "uploaderKind": f.uploader_kind,
        "uploaderId": f.uploader_id,
        "createdAt": f.created_at,
    })
}

fn memory_json(m: &ChannelMemoryRecord) -> Value {
    json!({
        "memoryId": m.memory_id,
        "channelId": m.channel_id,
        "version": m.version,
        "scope": m.scope,
        "sourceMessageIds": m.source_message_ids,
        "sourceFileIds": m.source_file_ids,
        "authorKind": m.author_kind,
        "authorId": m.author_id,
        "blobId": m.blob_id,
        "inlineSummary": m.inline_summary,
        "expiresAt": m.expires_at,
        "createdAt": m.created_at,
        "body": m.body,
    })
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 {
            return None;
        }
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        let v2 = if chunk[2] == b'=' { 0 } else { val(chunk[2])? };
        let v3 = if chunk[3] == b'=' { 0 } else { val(chunk[3])? };
        if chunk[2] == b'=' && chunk[3] != b'=' {
            return None;
        }
        let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use pharos_api::identity::ServerPrincipal;
    use pharos_server::{
        TenantCatalog,
        files_memory::{FileGrantee, FileVersionRef},
        tenant_access::TenantAccess,
    };
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct Authority(Arc<Mutex<HashMap<(String, String), String>>>);
    impl MembershipAuthority for Authority {
        type Error = ();
        async fn membership_id(&self, p: &str, org: &str) -> Result<Option<String>, ()> {
            Ok(self.0.lock().unwrap().get(&(p.into(), org.into())).cloned())
        }
        async fn is_member(&self, p: &str, org: &str) -> Result<bool, ()> {
            Ok(self.0.lock().unwrap().contains_key(&(p.into(), org.into())))
        }
        async fn organizations_for(&self, p: &str) -> Result<Vec<String>, ()> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter(|(u, _)| u == p)
                .map(|(_, o)| o.clone())
                .collect())
        }
    }

    struct Sessions;
    #[async_trait]
    impl SessionAuthenticator for Sessions {
        async fn authenticate(&self, h: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
            let p = h
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("fixture="))
                .ok_or(ReadError::Unauthenticated)?;
            if !["alice", "bob", "carol"].contains(&p) {
                return Err(ReadError::Unauthenticated);
            }
            Ok(ServerPrincipal { id: p.into() })
        }
    }

    fn actor(id: &str) -> ChatActor {
        ChatActor {
            kind: ChatActorKind::User,
            actor_id: id.into(),
            owner_principal_id: id.into(),
            membership_instance: format!("{id}-1"),
            session_ref: None,
        }
    }

    async fn http_call(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        user: Option<&str>,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        let method = method.to_owned();
        let path = path.to_owned();
        let user = user.map(str::to_owned);
        let extra: Vec<(String, String)> = extra_headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let body = body.to_vec();
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(addr).unwrap();
            let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
            if let Some(u) = user {
                req.push_str(&format!("Cookie: fixture={u}\r\n"));
            }
            for (k, v) in &extra {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
            req.push_str(&format!(
                "Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            ));
            stream.write_all(req.as_bytes()).unwrap();
            if !body.is_empty() {
                stream.write_all(&body).unwrap();
            }
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = std::str::from_utf8(&raw[..split]).unwrap();
            let mut lines = head.split("\r\n");
            let status: u16 = lines
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            let mut headers = HashMap::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                }
            }
            (status, headers, raw[split + 4..].to_vec())
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn files_versions_grants_signed_urls_memories_and_revocation_over_http() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let catalog = TenantCatalog::initialize(&root).unwrap();
        let authority = Authority::default();
        for p in ["alice", "bob", "carol"] {
            authority
                .0
                .lock()
                .unwrap()
                .insert((p.into(), "org".into()), format!("{p}-1"));
        }
        let access =
            TenantAccess::initialize(catalog, root.join("mapping.sqlite"), authority.clone())
                .unwrap();
        let tenant = access.provision("org").unwrap();
        let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
        let store = rt.collaboration().unwrap();
        let alice = actor("alice");
        let bob = actor("bob");
        let ch = store
            .create_channel(&alice, "ch-key", "Files")
            .unwrap()
            .channel_id;
        store
            .set_member(&alice, &ch, &bob, "member", true)
            .unwrap();

        let bridge = Arc::new(IdentityTenantBridge {
            sessions: Sessions,
            tenants: access,
        });
        let config = FilesConfig {
            max_file_bytes: 1024,
            tenant_quota_bytes: 2048,
            tenant_max_files: 10,
            retention_ms: 1000,
            signing_key: [42u8; 32],
            allow_octet_stream: false,
        };
        let app = files_memory_router(
            bridge,
            HashSet::from(["https://fixture.test".into()]),
            config.clone(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let files_path = format!("/api/v1/tenants/{}/channels/{ch}/files", tenant.as_str());
        let mems_path = format!("/api/v1/tenants/{}/channels/{ch}/memories", tenant.as_str());

        // Reject text/html upload.
        let (status, _, _) = http_call(
            addr,
            "POST",
            &files_path,
            Some("alice"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "text/html"),
                ("X-Pharos-File-Name", "evil.html"),
            ],
            b"<script>alert(1)</script>",
        )
        .await;
        assert_eq!(status, 400);

        // JSON base64 upload v1.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &files_path,
            Some("alice"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "application/json"),
            ],
            serde_json::json!({
                "name": "report.txt",
                "contentType": "text/plain",
                "contentBase64": "aGVsbG8gdjE=" // "hello v1"
            })
            .to_string()
            .as_bytes(),
        )
        .await;
        assert_eq!(status, 200);
        let v1: Value = serde_json::from_slice(&body).unwrap();
        let file_id = v1["file"]["fileId"].as_str().unwrap().to_owned();
        assert_eq!(v1["file"]["version"], 1);

        // Raw binary upload same name -> v2.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &files_path,
            Some("alice"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "text/plain"),
                ("X-Pharos-File-Name", "report.txt"),
            ],
            b"hello v2",
        )
        .await;
        assert_eq!(status, 200);
        let v2: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v2["file"]["fileId"], file_id);
        assert_eq!(v2["file"]["version"], 2);

        // Second file that carol is NOT granted.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &files_path,
            Some("alice"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "text/plain"),
                ("X-Pharos-File-Name", "private.txt"),
            ],
            b"members-only",
        )
        .await;
        assert_eq!(status, 200);
        let priv_v: Value = serde_json::from_slice(&body).unwrap();
        let priv_id = priv_v["file"]["fileId"].as_str().unwrap().to_owned();

        // Grant non-channel-member carol read access to report.txt v2 ONLY.
        rt.attach_channel_message_files_and_grants(
            &config,
            &alice,
            &ch,
            "msg-mention",
            &[FileVersionRef {
                file_id: file_id.clone(),
                version: 2,
            }],
            &[FileGrantee {
                kind: "user".into(),
                id: "carol".into(),
            }],
            1000,
        )
        .unwrap();

        // Carol cannot list channel files, nor mint URL for private.txt or v1.
        assert_eq!(
            http_call(addr, "GET", &files_path, Some("carol"), &[], b"")
                .await
                .0,
            403
        );
        assert_eq!(
            http_call(
                addr,
                "POST",
                &format!("{files_path}/{priv_id}/download-url"),
                Some("carol"),
                &[("Origin", "https://fixture.test")],
                b"",
            )
            .await
            .0,
            403
        );

        // Carol CAN mint download URL for report.txt v2 and download it with security headers.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &format!("{files_path}/{file_id}/download-url"),
            Some("carol"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "application/json"),
            ],
            b"{\"version\":2}",
        )
        .await;
        assert_eq!(status, 200);
        let dl_meta: Value = serde_json::from_slice(&body).unwrap();
        let dl_url = dl_meta["url"].as_str().unwrap().to_owned();
        let (status, headers, dl_bytes) =
            http_call(addr, "GET", &dl_url, None, &[], b"").await;
        assert_eq!(status, 200);
        assert_eq!(dl_bytes, b"hello v2");
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(headers.get("content-type").unwrap(), "text/plain");

        // Create Channel memory citing file_id.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &mems_path,
            Some("alice"),
            &[
                ("Origin", "https://fixture.test"),
                ("Content-Type", "application/json"),
            ],
            serde_json::json!({
                "scope": "channel",
                "sourceMessageIds": ["msg-mention"],
                "sourceFileIds": [file_id],
                "inlineSummary": "Report summary",
                "body": "Full summary body"
            })
            .to_string()
            .as_bytes(),
        )
        .await;
        assert_eq!(status, 200);
        let mem_created: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(mem_created["memory"]["version"], 1);

        let (status, _, body) = http_call(addr, "GET", &mems_path, Some("bob"), &[], b"").await;
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["memories"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Mint signed URL for bob on private.txt, then revoke bob's channel membership.
        let (status, _, body) = http_call(
            addr,
            "POST",
            &format!("{files_path}/{priv_id}/download-url"),
            Some("bob"),
            &[("Origin", "https://fixture.test")],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        let bob_url = serde_json::from_slice::<Value>(&body).unwrap()["url"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            http_call(addr, "GET", &bob_url, None, &[], b"").await.0,
            200
        );
        store
            .set_member(&alice, &ch, &bob, "member", false)
            .unwrap();
        assert_eq!(
            http_call(addr, "GET", &bob_url, None, &[], b"").await.0,
            403
        );

        // Soft-delete file_id -> invalidates carol's already-minted signed URL AND revokes derived memory!
        let (status, _, _) = http_call(
            addr,
            "DELETE",
            &format!("{files_path}/{file_id}"),
            Some("alice"),
            &[("Origin", "https://fixture.test")],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            http_call(addr, "GET", &dl_url, None, &[], b"").await.0,
            404
        );
        let (status, _, body) = http_call(addr, "GET", &mems_path, Some("alice"), &[], b"").await;
        assert_eq!(status, 200);
        assert!(
            serde_json::from_slice::<Value>(&body).unwrap()["memories"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        task.abort();
    }
}
