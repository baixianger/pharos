//! Minimal bearer-token auth for non-loopback `pharos-web` binds.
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
