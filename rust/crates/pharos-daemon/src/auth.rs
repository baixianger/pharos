//! Minimal bearer-token auth for non-loopback `pharos-daemon` binds.
//!
//! The web server is local-first: binds are restricted to loopback unless the
//! operator supplies a token (see [`crate::validate_bind`]). When a token is
//! configured every API route requires either:
//!
//! - `Authorization: Bearer <token>` (scheme case-insensitive), or
//! - `?token=<token>` in the query string — needed by browser `WebSocket`
//!   clients and simple clients that cannot set headers.
//!
//! Static Web UI assets are served outside the API router and therefore never
//! require auth. `/health` is also reachable unauthenticated so a client can
//! tell a live server apart from a wrong-token 401 before it has the token.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};

/// Liveness route that stays reachable without a token.
///
/// Kept in sync with `pharos_api::routes::HEALTH`; hardcoded here so the
/// middleware stays independent of the router crate.
const UNAUTHENTICATED_PATHS: &[&str] = &["/health"];

/// A validated, non-blank bearer token.
///
/// The inner value is private and its [`fmt::Debug`] implementation redacts the
/// secret so token material cannot leak into logs or test failures.
#[derive(Clone)]
pub struct AuthToken(Arc<str>);

impl AuthToken {
    /// Validate and wrap a token. Empty or whitespace-only tokens are rejected;
    /// surrounding whitespace is trimmed so the token is usable verbatim in an
    /// `Authorization: Bearer …` header.
    pub fn new(token: impl Into<String>) -> Result<Self, String> {
        let token = token.into();
        let token = token.trim();
        if token.is_empty() {
            return Err("auth token must not be empty or blank".to_string());
        }
        Ok(Self(Arc::from(token)))
    }

    /// Borrow the raw token (for client construction / logs where needed).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Constant-time-ish comparison against a candidate token.
    ///
    /// XORs every byte over the longer of the two inputs (missing bytes count
    /// as `0`) and folds the length difference into the same accumulator, so
    /// the loop runtime depends only on the longest input length, not on the
    /// position of the first mismatch.
    pub fn matches(&self, candidate: &str) -> bool {
        constant_time_eq(self.0.as_bytes(), candidate.as_bytes())
    }
}

impl fmt::Debug for AuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthToken(<redacted>)")
    }
}

fn constant_time_eq(expected: &[u8], candidate: &[u8]) -> bool {
    let mut diff: usize = expected.len() ^ candidate.len();
    let max = expected.len().max(candidate.len());
    for index in 0..max {
        let expected_byte = expected.get(index).copied().unwrap_or(0);
        let candidate_byte = candidate.get(index).copied().unwrap_or(0);
        diff |= usize::from(expected_byte ^ candidate_byte);
    }
    diff == 0
}

#[derive(Clone)]
struct BearerAuthState {
    token: AuthToken,
    chat_store: Option<Arc<pharos_chat::SqliteChatStore>>,
}

enum MemberCapabilityRoute {
    ReadGrant,
    ScopeRead,
    Messages,
    Reply,
    SelfMember(&'static str),
}
struct MemberCapabilityTarget {
    read_only: bool,
    conversation: pharos_chat::ConversationRef,
    member_id: Option<String>,
}
fn parse_member_capability_route(path: &str) -> Option<MemberCapabilityRoute> {
    let parts: Vec<_> = path.strip_prefix("/api/v1/channels/")?.split('/').collect();
    if parts.first().is_none_or(|id| id.is_empty()) {
        return None;
    }
    let child = parts.get(1) == Some(&"threads") && parts.len() >= 3;
    let rest = if child { &parts[3..] } else { &parts[1..] };
    match rest {
        [] => Some(MemberCapabilityRoute::ScopeRead),
        ["context"] if child => Some(MemberCapabilityRoute::ScopeRead),
        ["read-capabilities"] if child => Some(MemberCapabilityRoute::ReadGrant),
        ["threads"] if !child => Some(MemberCapabilityRoute::ScopeRead),
        ["members"] => Some(MemberCapabilityRoute::ScopeRead),
        ["messages"] => Some(MemberCapabilityRoute::Messages),
        ["reply"] => Some(MemberCapabilityRoute::Reply),
        ["members", member, action] if !member.is_empty() => match *action {
            "messages" => Some(MemberCapabilityRoute::SelfMember("messages")),
            "ack" => Some(MemberCapabilityRoute::SelfMember("ack")),
            "wake" => Some(MemberCapabilityRoute::SelfMember("wake")),
            "hooks" => Some(MemberCapabilityRoute::SelfMember("hooks")),
            "leave" => Some(MemberCapabilityRoute::SelfMember("leave")),
            _ => None,
        },
        _ => None,
    }
}
fn valid_member_token_for_route(
    store: Option<&pharos_chat::SqliteChatStore>,
    target: MemberCapabilityTarget,
    raw_token: &str,
) -> bool {
    let Some(store) = store else {
        return false;
    };
    let member = if target.read_only {
        store
            .authenticate_chat_read_token(&target.conversation, raw_token)
            .ok()
            .flatten()
    } else {
        store
            .authenticate_chat_token(&target.conversation, raw_token)
            .ok()
            .flatten()
            .map(|cap| cap.member_id)
    };
    member.is_some_and(|member| {
        target
            .member_id
            .as_ref()
            .is_none_or(|expected| expected == &member)
    })
}

/// Axum middleware: require a valid bearer token on API routes.
///
/// Accepts `Authorization: Bearer <token>` (scheme case-insensitive) or the
/// `token` query parameter. Unauthenticated liveness paths
/// ([`UNAUTHENTICATED_PATHS`]) pass through, and member-capability routes
/// carrying a cryptographically verified `X-Pharos-Member-Token` (never for
/// `human`) pass through to per-member handler checks.
async fn require_bearer_with_state(
    State(auth): State<BearerAuthState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if UNAUTHENTICATED_PATHS.contains(&path)
        || path == "/api/v1/threads"
        || path.starts_with("/api/v1/threads/")
    {
        return next.run(request).await;
    }
    // The origin host validates this scope-exact capability; the relay has no
    // copy of its authorization store. Closed routes only, never admin paths.
    if pharos_http::peer_chat::is_scoped_relay_path(path, request.method())
        && request
            .headers()
            .get("x-pharos-member-token")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                !value.trim().is_empty()
                    && value.len() <= 8192
                    && !value.chars().any(char::is_control)
            })
    {
        return next.run(request).await;
    }
    let route = parse_member_capability_route(path);
    let (mut parts, body) = request.into_parts();
    // Use the same strict, exactly-once path decoding as the actual handlers.
    // Raw URI segments would reject spaces/Unicode/encoded '@'; hand-decoding
    // again could authorize a different literal-percent identity.
    let method = parts.method.clone();
    let allowed = match &route {
        Some(MemberCapabilityRoute::ReadGrant) => method == axum::http::Method::POST,
        Some(MemberCapabilityRoute::ScopeRead) => method == axum::http::Method::GET,
        Some(MemberCapabilityRoute::Messages) => {
            method == axum::http::Method::GET || method == axum::http::Method::POST
        }
        Some(MemberCapabilityRoute::Reply) => method == axum::http::Method::POST,
        Some(MemberCapabilityRoute::SelfMember(action)) => match *action {
            "messages" => method == axum::http::Method::GET,
            "hooks" => method == axum::http::Method::GET || method == axum::http::Method::POST,
            _ => method == axum::http::Method::POST,
        },
        None => false,
    };
    let target = if allowed {
        Path::<HashMap<String, String>>::from_request_parts(&mut parts, &())
            .await
            .ok()
            .and_then(|Path(ids)| {
                let channel = ids.get("channelId")?;
                let conversation = match ids.get("threadId") {
                    Some(thread) if !matches!(route, Some(MemberCapabilityRoute::ReadGrant)) => {
                        pharos_chat::ConversationRef::thread(channel, thread)
                    }
                    Some(_) => pharos_chat::ConversationRef::channel(channel),
                    None => pharos_chat::ConversationRef::channel(channel),
                };
                let member_id = if matches!(route, Some(MemberCapabilityRoute::SelfMember(_))) {
                    Some(ids.get("memberId")?.clone())
                } else {
                    None
                };
                Some(MemberCapabilityTarget {
                    read_only: method == axum::http::Method::GET
                        && matches!(
                            route,
                            Some(
                                MemberCapabilityRoute::ScopeRead | MemberCapabilityRoute::Messages
                            )
                        ),
                    conversation,
                    member_id,
                })
            })
    } else {
        None
    };
    let request = axum::extract::Request::from_parts(parts, body);
    if let Some(target) = target
        && let Some(raw_token) = request
            .headers()
            .get("x-pharos-member-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && valid_member_token_for_route(auth.chat_store.as_deref(), target, raw_token)
    {
        return next.run(request).await;
    }

    let candidate = header_token(&request).or_else(|| query_token(&request));
    if candidate.is_some_and(|candidate| auth.token.matches(&candidate)) {
        return next.run(request).await;
    }

    unauthorized()
}

pub async fn require_bearer(
    State(token): State<AuthToken>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let auth = BearerAuthState {
        token,
        chat_store: None,
    };
    require_bearer_with_state(State(auth), request, next).await
}

/// Node owner auth accepts only the Authorization header; it never accepts
/// tokens in URLs, member headers, or unauthenticated health exceptions.
pub fn with_node_owner_auth(router: Router, token: AuthToken) -> Router {
    router.layer(middleware::from_fn_with_state(token, require_node_owner))
}
async fn require_node_owner(
    State(token): State<AuthToken>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if header_token(&request).is_some_and(|candidate| token.matches(&candidate)) {
        next.run(request).await
    } else {
        unauthorized()
    }
}

/// Apply [`require_bearer`] to every route currently in `router`.
///
/// Routes/fallback added after this call are not wrapped, so build the API
/// router first and add the static-file fallback afterwards.
pub fn with_bearer_auth(router: Router, token: AuthToken) -> Router {
    with_bearer_auth_and_store(router, token, None)
}

/// Apply bearer auth while cryptographically verifying `X-Pharos-Member-Token`
/// against `chat_store` on member-capability routes.
pub fn with_bearer_auth_and_store(
    router: Router,
    token: AuthToken,
    chat_store: Option<Arc<pharos_chat::SqliteChatStore>>,
) -> Router {
    let state = BearerAuthState { token, chat_store };
    router.layer(middleware::from_fn_with_state(
        state,
        require_bearer_with_state,
    ))
}

fn header_token(request: &axum::extract::Request) -> Option<String> {
    let value = request.headers().get(header::AUTHORIZATION)?;
    let value = value.to_str().ok()?;
    let mut parts = value.split_whitespace();
    let scheme = parts.next()?;
    let candidate = parts.next()?;
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(candidate.to_string())
}

fn query_token(request: &axum::extract::Request) -> Option<String> {
    Query::<HashMap<String, String>>::try_from_uri(request.uri())
        .ok()
        .and_then(|query| query.0.get("token").cloned())
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": {
                "code": "unauthorized",
                "message": "missing or invalid bearer token",
            }
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request;
    use axum::routing::get;
    use serde_json::Value;
    use tower::ServiceExt;

    fn token() -> AuthToken {
        AuthToken::new("s3cret-token").expect("valid token")
    }

    #[tokio::test]
    async fn paired_chat_defers_only_closed_scoped_operations_to_owner() {
        let root = tempfile::tempdir().unwrap();
        let state =
            pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path())).unwrap();
        let app = with_bearer_auth_and_store(
            pharos_http::api_router(state.clone()),
            token(),
            state.chat_store.clone(),
        );
        for (method, path, capability, expected) in [
            (
                "GET",
                "/api/v1/peer-chat/owner/channels/c/threads/t/context",
                Some("origin-only-capability"),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                "GET",
                "/api/v1/peer-chat/owner/channels/c/threads/t/context",
                None,
                StatusCode::UNAUTHORIZED,
            ),
            (
                "POST",
                "/api/v1/peer-chat/owner/channels/c/threads/t/read-capabilities",
                Some("origin-only-capability"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "GET",
                "/api/v1/channels/c/threads/t/context",
                Some("origin-only-capability"),
                StatusCode::UNAUTHORIZED,
            ),
        ] {
            let mut request = Request::builder().method(method).uri(path);
            if let Some(capability) = capability {
                request = request.header("x-pharos-member-token", capability);
            }
            let response = app
                .clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }

    fn scoped_store(
        ids: &[&str],
        members: &[&str],
    ) -> (tempfile::TempDir, Arc<pharos_chat::SqliteChatStore>) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("auth.sqlite3");
        let store = Arc::new(pharos_chat::SqliteChatStore::open(&path).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();
        for channel in ids {
            conn.execute(
                "INSERT INTO channels VALUES(?1,?2,0,0)",
                rusqlite::params![channel, format!("unrelated display title {channel}")],
            )
            .unwrap();
            for member in members {
                conn.execute(
                    "INSERT INTO channel_memberships VALUES(?1,?2,?3,?3,'agent',0)",
                    rusqlite::params![format!("{channel}:{member}"), channel, member],
                )
                .unwrap();
            }
        }
        (root, store)
    }

    fn app() -> Router {
        with_bearer_auth(
            Router::new()
                .route("/api/v1/channels", get(|| async { "threads-ok" }))
                .route("/health", get(|| async { "healthy" })),
            token(),
        )
    }

    async fn call(app: Router, request: Request<axum::body::Body>) -> (StatusCode, String) {
        let response = app.oneshot(request).await.expect("router call");
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn get_request(uri: &str) -> Request<axum::body::Body> {
        Request::builder()
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    async fn unauthorized_body(app: Router, request: Request<axum::body::Body>) {
        let (status, body) = call(app, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let json: Value = serde_json::from_str(&body).expect("json error body");
        assert_eq!(json["error"]["code"], "unauthorized");
        assert_eq!(json["error"]["message"], "missing or invalid bearer token");
    }

    #[tokio::test]
    async fn missing_authorization_is_401() {
        unauthorized_body(app(), get_request("/api/v1/channels")).await;
    }

    #[tokio::test]
    async fn wrong_token_is_401() {
        let request = Request::builder()
            .uri("/api/v1/channels")
            .header(header::AUTHORIZATION, "Bearer not-the-token")
            .body(axum::body::Body::empty())
            .unwrap();
        unauthorized_body(app(), request).await;
    }

    #[tokio::test]
    async fn wrong_query_token_is_401() {
        unauthorized_body(app(), get_request("/api/v1/channels?token=nope")).await;
    }

    #[tokio::test]
    async fn correct_bearer_header_is_200() {
        let request = Request::builder()
            .uri("/api/v1/channels")
            .header(header::AUTHORIZATION, "Bearer s3cret-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, body) = call(app(), request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "threads-ok");
    }

    #[tokio::test]
    async fn member_capabilities_use_the_same_decoded_identity_as_handlers() {
        use axum::extract::Path;
        let groups = [
            "review & 讨论",
            "percent%20room",
            "percent room",
            "odd/members/other",
        ];
        let (_root, store) = scoped_store(&groups, &["human", "agent@mini"]);
        let credentials: Vec<_> = groups
            .iter()
            .map(|id| {
                store
                    .issue_chat_member_token(
                        &pharos_api::ConversationRef::channel(*id),
                        "agent@mini",
                    )
                    .unwrap()
            })
            .collect();
        let app = with_bearer_auth_and_store(
            Router::new()
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/messages",
                    get(
                        |Path((thread, member)): Path<(String, String)>| async move {
                            format!("{thread}:{member}")
                        },
                    ),
                )
                .route(
                    "/api/v1/channels/{channelId}/reply",
                    axum::routing::post(|Path(thread): Path<String>| async move { thread }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/token",
                    axum::routing::post(|| async { "admin-only" }),
                ),
            token(),
            Some(store.clone()),
        );
        for (group, credential) in groups.into_iter().zip(&credentials) {
            let mut url = reqwest::Url::parse("http://localhost").unwrap();
            url.path_segments_mut().unwrap().extend([
                "api",
                "v1",
                "channels",
                group,
                "members",
                "agent@mini",
                "messages",
            ]);
            let path = url.path().replace('@', "%40");
            let req = Request::builder()
                .uri(&path)
                .header("x-pharos-member-token", credential)
                .body(axum::body::Body::empty())
                .unwrap();
            let (status, body) = call(app.clone(), req).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "encoded member route must authenticate"
            );
            assert_eq!(body, format!("{group}:agent@mini"));
            let reply = path.split("/members/").next().unwrap().to_string() + "/reply";
            let req = Request::builder()
                .method("POST")
                .uri(reply)
                .header("x-pharos-member-token", credential)
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(
                call(app.clone(), req).await,
                (StatusCode::OK, group.to_string())
            );
        }
        // Decoding exactly once must distinguish a literal "%20" group from
        // the different group whose name actually contains a space.
        for path in [
            "/api/v1/channels/percent%20room/members/agent%40mini/messages",
            "/api/v1/channels/percent%2520room/members/other/messages",
            "/api/v1/channels/percent%2520room/members/agent%40mini/token",
            "/api/v1/channels/%FF/members/agent%40mini/messages",
        ] {
            let req = Request::builder()
                .method(if path.ends_with("/token") {
                    "POST"
                } else {
                    "GET"
                })
                .uri(path)
                .header("x-pharos-member-token", &credentials[1])
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(call(app.clone(), req).await.0, StatusCode::UNAUTHORIZED);
        }
    }

    #[tokio::test]
    async fn member_token_bypasses_bearer_only_on_verified_member_capability_routes() {
        let (_root, store) = scoped_store(&["t1"], &["human", "m1", "m2"]);
        let valid_m1_token = store
            .issue_chat_member_token(&pharos_api::ConversationRef::channel("t1"), "m1")
            .unwrap();

        let app = with_bearer_auth_and_store(
            Router::new()
                .route(
                    "/api/v1/channels/{channelId}/reply",
                    axum::routing::post(|| async { "reply-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/messages",
                    axum::routing::get(|| async { "messages-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/ack",
                    axum::routing::post(|| async { "ack-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/token",
                    axum::routing::post(|| async { "mint-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/hooks",
                    axum::routing::post(|| async { "hook-handler" })
                        .get(|| async { "hook-cursor-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/wake",
                    axum::routing::post(|| async { "wake-handler" }),
                )
                .route(
                    "/api/v1/channels/{channelId}/members/{memberId}/leave",
                    axum::routing::post(|| async { "leave-handler" }),
                ),
            token(),
            Some(store),
        );
        // Valid member token is allowed into /reply, /members/m1/messages, /members/m1/ack.
        let reply_req = Request::builder()
            .method("POST")
            .uri("/api/v1/channels/t1/reply")
            .header("x-pharos-member-token", &valid_m1_token)
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, body) = call(app.clone(), reply_req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "reply-handler");

        let read_req = Request::builder()
            .method("GET")
            .uri("/api/v1/channels/t1/members/m1/messages")
            .header("x-pharos-member-token", &valid_m1_token)
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, body) = call(app.clone(), read_req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "messages-handler");

        for suffix in ["hooks", "wake", "leave"] {
            let req = Request::builder()
                .method("POST")
                .uri(format!("/api/v1/channels/t1/members/m1/{suffix}"))
                .header("x-pharos-member-token", &valid_m1_token)
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(call(app.clone(), req).await.0, StatusCode::OK);
            let req = Request::builder()
                .method("POST")
                .uri(format!("/api/v1/channels/t1/members/m2/{suffix}"))
                .header("x-pharos-member-token", &valid_m1_token)
                .body(axum::body::Body::empty())
                .unwrap();
            unauthorized_body(app.clone(), req).await;
        }
        for (member, expected) in [("m1", StatusCode::OK), ("m2", StatusCode::UNAUTHORIZED)] {
            let req = Request::builder()
                .method("GET")
                .uri(format!("/api/v1/channels/t1/members/{member}/hooks"))
                .header("x-pharos-member-token", &valid_m1_token)
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(call(app.clone(), req).await.0, expected);
        }

        // Arbitrary/forged non-empty member header is 401 (never bypasses Bearer!).
        let forged_req = Request::builder()
            .method("POST")
            .uri("/api/v1/channels/t1/reply")
            .header("x-pharos-member-token", "forged-non-empty")
            .body(axum::body::Body::empty())
            .unwrap();
        unauthorized_body(app.clone(), forged_req).await;

        // Cross-member access on /members/m2/messages is 401.
        let cross_req = Request::builder()
            .method("GET")
            .uri("/api/v1/channels/t1/members/m2/messages")
            .header("x-pharos-member-token", &valid_m1_token)
            .body(axum::body::Body::empty())
            .unwrap();
        unauthorized_body(app.clone(), cross_req).await;

        // `human` cannot be accessed with a member token (401).
        let human_req = Request::builder()
            .method("GET")
            .uri("/api/v1/channels/t1/members/human/messages")
            .header("x-pharos-member-token", &valid_m1_token)
            .body(axum::body::Body::empty())
            .unwrap();
        unauthorized_body(app.clone(), human_req).await;

        // Member token must NOT bypass Bearer auth on admin token-minting routes.
        let mint_req = Request::builder()
            .method("POST")
            .uri("/api/v1/channels/t1/members/m1/token")
            .header("x-pharos-member-token", &valid_m1_token)
            .body(axum::body::Body::empty())
            .unwrap();
        unauthorized_body(app, mint_req).await;
    }

    #[tokio::test]
    async fn bearer_scheme_is_case_insensitive() {
        let request = Request::builder()
            .uri("/api/v1/channels")
            .header(header::AUTHORIZATION, "bEaReR s3cret-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, _) = call(app(), request).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn correct_query_token_is_200() {
        let (status, body) = call(app(), get_request("/api/v1/channels?token=s3cret-token")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "threads-ok");
    }

    #[tokio::test]
    async fn health_stays_public() {
        let (status, body) = call(app(), get_request("/health")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "healthy");
    }

    #[test]
    fn new_rejects_empty_and_blank_tokens() {
        assert!(AuthToken::new("").is_err());
        assert!(AuthToken::new("   ").is_err());
        assert!(AuthToken::new("\t\n ").is_err());
        assert!(AuthToken::new("token").is_ok());
    }

    #[test]
    fn new_trims_surrounding_whitespace_so_headers_work() {
        let padded = AuthToken::new("  padded-token \n").expect("padded token");
        assert!(padded.matches("padded-token"));
        assert!(!padded.matches("  padded-token \n"));
        assert_eq!(padded.as_str(), "padded-token");
    }

    #[test]
    fn matches_accepts_exact_and_rejects_mismatches() {
        let token = token();
        assert!(token.matches("s3cret-token"));
        assert!(!token.matches("s3cret-toke"));
        assert!(!token.matches("s3cret-token-extra"));
        assert!(!token.matches(""));
        assert!(!token.matches("S3CRET-TOKEN"));
        assert!(!token.matches("s3cret-tokem"));
    }

    #[test]
    fn matches_folds_length_differences() {
        // A shared prefix with a longer candidate must not compare equal, and
        // the length fold must not be truncated (256-byte difference would
        // vanish if the length XOR were squeezed into a single byte).
        let token = AuthToken::new("abcd").unwrap();
        assert!(token.matches("abcd"));
        assert!(!token.matches("abcde"));
        assert!(!token.matches(&format!("abcd{}", "x".repeat(252))));
        assert!(!token.matches(&"x".repeat(256)));
    }

    #[test]
    fn constant_time_eq_is_correct_for_all_short_cases() {
        for a in ["", "a", "ab", "abc"] {
            for b in ["", "a", "ab", "abc", "abcd"] {
                assert_eq!(constant_time_eq(a.as_bytes(), b.as_bytes()), a == b);
            }
        }
    }

    #[test]
    fn debug_redacts_token() {
        let rendered = format!("{token:?}", token = token());
        assert!(rendered.contains("redacted"));
        assert!(!rendered.contains("s3cret-token"));
    }
}

// Browser streaming is explicitly enabled by an operator-provided Origin. The
// owner bearer remains the sole authority for issuing short-lived tickets.
#[derive(Clone)]
struct BrowserStreamState {
    owner: AuthToken,
    node: pharos_http::state::NodeState,
    origin: axum::http::HeaderValue,
    tickets: Arc<std::sync::Mutex<HashMap<String, (String, std::time::Instant)>>>,
    pending: Arc<tokio::sync::Semaphore>,
}

fn consume_stream_ticket(
    tickets: &std::sync::Mutex<HashMap<String, (String, std::time::Instant)>>,
    ticket: &str,
    path: &str,
) -> bool {
    let Ok(mut entries) = tickets.lock() else {
        return false;
    };
    let Some((expected_path, expires)) = entries.remove(ticket) else {
        return false;
    };
    expected_path == path && std::time::Instant::now() < expires
}

/// Enable scoped browser streams for a Node bound to loopback. `origin` must
/// come from trusted operator configuration, never from an HTTP request.
pub fn with_node_browser_streams(
    router: Router,
    owner: AuthToken,
    node: pharos_http::state::NodeState,
    origin: &str,
) -> Result<Router, String> {
    let uri: axum::http::Uri = origin.parse().map_err(|_| "invalid browser Origin")?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.authority().is_none()
        || origin
            != format!(
                "{}://{}",
                uri.scheme_str().unwrap_or_default(),
                uri.authority().map_or("", |a| a.as_str())
            )
        || uri.authority().is_some_and(|v| v.as_str().contains('@'))
    {
        return Err("browser Origin must be an exact HTTP(S) origin".into());
    }
    let origin = origin.parse().map_err(|_| "invalid browser Origin")?;
    let state = BrowserStreamState {
        owner,
        node,
        origin,
        tickets: Arc::new(std::sync::Mutex::new(HashMap::new())),
        pending: Arc::new(tokio::sync::Semaphore::new(64)),
    };
    Ok(router
        .route(
            "/api/v1/sessions/{id}/stream-tickets",
            axum::routing::post(issue_stream_ticket),
        )
        .layer(axum::Extension(state.clone()))
        .layer(middleware::from_fn_with_state(state, browser_stream_auth)))
}

fn decode_path_segment(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let digits = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            output.push(u8::from_str_radix(digits, 16).ok()?);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    let result = String::from_utf8(output).ok()?;
    (!result.is_empty()).then_some(result)
}

fn stream_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/api/v1/sessions/")?;
    let parts: Vec<_> = rest.split('/').collect();
    match parts.as_slice() {
        [id, "surface", "stream"] => {
            Some(serde_json::json!([decode_path_segment(id)?, "surface"]).to_string())
        }
        [id, "events"] => {
            Some(serde_json::json!([decode_path_segment(id)?, "session-events"]).to_string())
        }
        [id, "terminal", stream] => Some(
            serde_json::json!([
                decode_path_segment(id)?,
                "terminal",
                decode_path_segment(stream)?
            ])
            .to_string(),
        ),
        _ => None,
    }
}

async fn browser_stream_auth(
    State(state): State<BrowserStreamState>,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    use axum::http::{HeaderValue, Method};
    let origin_matches = request.headers().get_all(header::ORIGIN).iter().count() == 1
        && request.headers().get(header::ORIGIN) == Some(&state.origin);
    let is_ticket = request.uri().path().starts_with("/api/v1/sessions/")
        && request.uri().path().ends_with("/stream-tickets");
    if request.method() == Method::OPTIONS
        && origin_matches
        && request.uri().path().starts_with("/api/v1/")
    {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, state.origin.clone());
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PATCH, DELETE"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("authorization, content-type"),
        );
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        return response;
    }
    let authorized =
        header_token(&request).is_some_and(|candidate| state.owner.matches(&candidate));
    if !authorized {
        let upgrade = request.method() == Method::GET
            && stream_path(request.uri().path()).is_some()
            && request
                .headers()
                .get(header::UPGRADE)
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
        if !origin_matches || !upgrade {
            return unauthorized();
        }
        let Ok(permit) = state.pending.clone().try_acquire_owned() else {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        };
        let path = stream_path(request.uri().path()).expect("stream path checked");
        let tickets = state.tickets.clone();
        let permit = Arc::new(permit);
        request
            .extensions_mut()
            .insert(pharos_http::surface::StreamFirstFrameAuth(Arc::new(
                move |ticket| {
                    let _permit = &permit;
                    consume_stream_ticket(&tickets, ticket, &path)
                },
            )));
    } else if is_ticket && !origin_matches {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    if origin_matches {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, state.origin.clone());
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
    response
}

async fn issue_stream_ticket(
    axum::Extension(state): axum::Extension<BrowserStreamState>,
    Path(session): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    use std::io::Read;
    let Some(object) = body.as_object() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if state.node.sessions.get_session(&session).await.is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = match object.get("kind").and_then(|v| v.as_str()) {
        Some("session-events") if object.len() == 1 => {
            serde_json::json!([session, "session-events"]).to_string()
        }
        Some("surface") if object.len() == 1 => {
            if state
                .node
                .surfaces
                .snapshot(&session)
                .ok()
                .flatten()
                .is_none()
            {
                return StatusCode::NOT_FOUND.into_response();
            }
            serde_json::json!([session, "surface"]).to_string()
        }
        Some("terminal") if object.len() == 2 => {
            let Some(snapshot) = state.node.surfaces.snapshot(&session).ok().flatten() else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let Some(stream) = object
                .get("streamId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let listed = snapshot
                .sections
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.sessions.iter().any(|item| item.id == stream));
            let retained = state
                .node
                .surfaces
                .store()
                .and_then(|store| store.read_terminal(&session, stream).ok().flatten())
                .is_some();
            if !listed && !retained {
                return StatusCode::NOT_FOUND.into_response();
            }
            serde_json::json!([session, "terminal", stream]).to_string()
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let mut bytes = [0_u8; 32];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let ticket: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let now = std::time::Instant::now();
    let Ok(mut entries) = state.tickets.lock() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    entries.retain(|_, (_, expiry)| *expiry > now);
    if entries.len() >= 1024 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    entries.insert(
        ticket.clone(),
        (path, now + std::time::Duration::from_secs(30)),
    );
    let mut response =
        Json(serde_json::json!({"ticket": ticket, "expiresInSeconds": 30})).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod browser_stream_tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Method, Request},
    };
    use tower::ServiceExt;

    fn node() -> (tempfile::TempDir, pharos_http::NodeState) {
        let dir = tempfile::tempdir().unwrap();
        let identity = pharos_mesh::load_or_init_node_control(dir.path(), "fixture").unwrap();
        let node = pharos_http::build_node_state(pharos_http::NodeOptions {
            data_dir: dir.path().to_path_buf(),
            identity,
            session_adapter: pharos_http::services::SessionAdapterChoice::None,
        })
        .unwrap();
        (dir, node)
    }

    #[test]
    fn paths_are_scoped_to_decoded_segments() {
        assert_eq!(
            stream_path("/api/v1/sessions/a%2Fb/surface/stream"),
            Some(serde_json::json!(["a/b", "surface"]).to_string())
        );
        assert_ne!(
            stream_path("/api/v1/sessions/a/b/surface/stream"),
            stream_path("/api/v1/sessions/a%2Fb/surface/stream")
        );
        assert_eq!(stream_path("/api/v1/events"), None);
        assert_eq!(stream_path("/api/v1/sessions/%zz/surface/stream"), None);
    }

    #[test]
    fn expired_and_wrong_scope_tickets_are_consumed() {
        let tickets = std::sync::Mutex::new(HashMap::from([
            (
                "expired".to_string(),
                (
                    "one".to_string(),
                    std::time::Instant::now() - std::time::Duration::from_secs(1),
                ),
            ),
            (
                "wrong".to_string(),
                (
                    "one".to_string(),
                    std::time::Instant::now() + std::time::Duration::from_secs(30),
                ),
            ),
        ]));
        assert!(!consume_stream_ticket(&tickets, "expired", "one"));
        assert!(!consume_stream_ticket(&tickets, "wrong", "two"));
        assert!(!consume_stream_ticket(&tickets, "wrong", "one"));
    }

    #[tokio::test]
    async fn origin_preflight_and_header_authority_are_narrow() {
        let (_dir, node) = node();
        let router = with_node_browser_streams(
            pharos_http::node_router(node.clone()),
            AuthToken::new("owner").unwrap(),
            node,
            "https://app.example",
        )
        .unwrap();
        let preflight = Request::builder()
            .method(Method::OPTIONS)
            .uri("/api/v1/sessions/s/stream-tickets")
            .header("origin", "https://app.example")
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(preflight).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "https://app.example"
        );
        assert!(
            !response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
        );
        let foreign = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/sessions/s/stream-tickets")
            .header("origin", "https://evil.example")
            .header("authorization", "Bearer owner")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"kind":"surface"}"#))
            .unwrap();
        assert_eq!(
            router.clone().oneshot(foreign).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let events = Request::builder()
            .uri("/api/v1/events")
            .header("origin", "https://app.example")
            .header("upgrade", "websocket")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(events).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn ticket_is_consumed_by_one_scoped_socket_before_private_output() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
        let (_dir, mut node) = node();
        node.sessions = Arc::new(pharos_http::services::FakeSessionService::new(
            node.events.clone(),
        ));
        let snapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion":1, "sessionId":"fake-session-1", "revision":1,
            "generatedAt":"2026-11-13T00:00:01Z", "adapterKind":"dsh",
            "capabilities":[], "sections":{}
        }))
        .unwrap();
        node.surfaces
            .store()
            .unwrap()
            .write_snapshot(&snapshot)
            .unwrap();
        node.surfaces
            .store()
            .unwrap()
            .append_terminal(
                "fake-session-1",
                "term-1",
                b"retained output",
                "2026-11-13T00:00:01Z",
            )
            .unwrap();
        let events = node.events.clone();
        let summary = node.sessions.get_session("fake-session-1").await.unwrap();
        let app = with_node_browser_streams(
            pharos_http::node_router(node.clone()),
            AuthToken::new("owner").unwrap(),
            node,
            "https://app.example",
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let response = client
            .post(format!(
                "http://{addr}/api/v1/sessions/fake-session-1/stream-tickets"
            ))
            .header("origin", "https://app.example")
            .bearer_auth("owner")
            .json(&serde_json::json!({"kind":"surface"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let missing_terminal = client
            .post(format!(
                "http://{addr}/api/v1/sessions/fake-session-1/stream-tickets"
            ))
            .header("origin", "https://app.example")
            .bearer_auth("owner")
            .json(&serde_json::json!({"kind":"terminal", "streamId":"missing"}))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_terminal.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body: serde_json::Value = response.json().await.unwrap();
        let ticket = body["ticket"].as_str().unwrap();
        let connect = || {
            let mut request = format!("ws://{addr}/api/v1/sessions/fake-session-1/surface/stream")
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert(header::ORIGIN, "https://app.example".parse().unwrap());
            request
        };
        let (mut first, _) = tokio_tungstenite::connect_async(connect()).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), first.next())
                .await
                .is_err()
        );
        first
            .send(Message::Text(
                serde_json::json!({"type":"authenticate", "ticket":ticket})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), first.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Text(_)));
        let (mut replay, _) = tokio_tungstenite::connect_async(connect()).await.unwrap();
        replay
            .send(Message::Text(
                serde_json::json!({"type":"authenticate", "ticket":ticket})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), replay.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Close(Some(close)) if u16::from(close.code) == 1008));
        let response = client
            .post(format!(
                "http://{addr}/api/v1/sessions/fake-session-1/stream-tickets"
            ))
            .header("origin", "https://app.example")
            .bearer_auth("owner")
            .json(&serde_json::json!({"kind":"terminal", "streamId":"term-1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let terminal_ticket: serde_json::Value = response.json().await.unwrap();
        let mut terminal_request =
            format!("ws://{addr}/api/v1/sessions/fake-session-1/terminal/term-1")
                .into_client_request()
                .unwrap();
        terminal_request
            .headers_mut()
            .insert(header::ORIGIN, "https://app.example".parse().unwrap());
        let (mut terminal, _) = tokio_tungstenite::connect_async(terminal_request)
            .await
            .unwrap();
        terminal
            .send(Message::Text(
                serde_json::json!({"type":"authenticate", "ticket":terminal_ticket["ticket"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), terminal.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Text(text) if text.contains("terminal.attached")));
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), terminal.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            matches!(frame, Message::Text(text) if text.contains("terminal.output") && text.contains("cmV0YWluZWQgb3V0cHV0"))
        );
        let response = client
            .post(format!(
                "http://{addr}/api/v1/sessions/fake-session-1/stream-tickets"
            ))
            .header("origin", "https://app.example")
            .bearer_auth("owner")
            .json(&serde_json::json!({"kind":"surface"}))
            .send()
            .await
            .unwrap();
        let second: serde_json::Value = response.json().await.unwrap();
        let mut foreign_request = format!("ws://{addr}/api/v1/sessions/foreign/surface/stream")
            .into_client_request()
            .unwrap();
        foreign_request
            .headers_mut()
            .insert(header::ORIGIN, "https://app.example".parse().unwrap());
        let (mut foreign, _) = tokio_tungstenite::connect_async(foreign_request)
            .await
            .unwrap();
        foreign
            .send(Message::Text(
                serde_json::json!({"type":"authenticate", "ticket":second["ticket"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), foreign.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Close(Some(close)) if u16::from(close.code) == 1008));
        let mut bad_origin = connect();
        bad_origin
            .headers_mut()
            .insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(tokio_tungstenite::connect_async(bad_origin).await.is_err());
        let response = client
            .post(format!(
                "http://{addr}/api/v1/sessions/fake-session-1/stream-tickets"
            ))
            .header("origin", "https://app.example")
            .bearer_auth("owner")
            .json(&serde_json::json!({"kind":"session-events"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let ticket: serde_json::Value = response.json().await.unwrap();
        let mut event_request = format!("ws://{addr}/api/v1/sessions/fake-session-1/events")
            .into_client_request()
            .unwrap();
        event_request
            .headers_mut()
            .insert(header::ORIGIN, "https://app.example".parse().unwrap());
        let (mut event_socket, _) = tokio_tungstenite::connect_async(event_request)
            .await
            .unwrap();
        event_socket
            .send(Message::Text(
                serde_json::json!({"type":"authenticate", "ticket":ticket["ticket"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frame = event_socket.next().await.unwrap().unwrap();
        assert!(matches!(frame, Message::Text(text) if text.contains("sessionResyncRequired")));
        let mut other = summary.clone();
        other.session_id = "foreign".into();
        events.publish(pharos_api::ClientEvent::SessionUpdated { session: other });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), event_socket.next())
                .await
                .is_err()
        );
        events.publish(pharos_api::ClientEvent::SessionUpdated { session: summary });
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), event_socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Text(text) if text.contains("fake-session-1")));
        events.publish(pharos_api::ClientEvent::TurnCompleted {
            turn: pharos_api::CanonicalTurn {
                turn_id: "turn-1".into(),
                session_id: "fake-session-1".into(),
                turn_number: 1,
                status: pharos_api::TurnStatus::Completed,
                created_at: "2026-11-13T00:00:01Z".into(),
                completed_at: None,
                assistant_text: vec![],
                parts: vec![],
            },
        });
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), event_socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, Message::Text(text) if text.contains("turn-1")));
        server.abort();
    }
}
