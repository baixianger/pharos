//! Machine pairing is owner-only, never a scoped Chat/member relay operation.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use pharos_chat::ChatService;
use tower::ServiceExt;
#[tokio::test]
async fn pairing_routes_require_owner_bearer_not_member_or_relay_headers() {
    let root = tempfile::tempdir().unwrap();
    let mut state =
        pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path())).unwrap();
    pharos_http::machine_mesh::start_machine_mesh(&mut state, &root.path().join("mesh"))
        .await
        .unwrap();
    let store = state.chat_store.as_ref().unwrap();
    let channel = store
        .create_channel(
            "owner auth fixture",
            &[],
            &["fixture-agent".into()],
            "auth-fixture",
        )
        .unwrap();
    let member_token = store
        .issue_chat_member_token(
            &pharos_api::ConversationRef::channel(&channel.channel_id),
            "fixture-agent",
        )
        .unwrap();
    let app = pharos_daemon::api_router_with_token(
        state,
        Some(pharos_daemon::AuthToken::new("owned-owner-token").unwrap()),
    );
    for (method, path) in [
        ("GET", "status"),
        ("POST", "activate"),
        ("POST", "invitations"),
        ("POST", "join"),
        ("POST", "publish"),
    ] {
        for header in [None, Some(member_token.as_str())] {
            let mut request = Request::builder()
                .method(method)
                .uri(format!("/api/v1/pairing/{path}"))
                .header("content-type", "application/json");
            if let Some(value) = header {
                request = request.header("x-pharos-member-token", value);
            }
            let allowed = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/channels/{}/members/fixture-agent/messages",
                            channel.channel_id
                        ))
                        .header("x-pharos-member-token", &member_token)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(allowed.status(), StatusCode::OK);
            let response = app
                .clone()
                .oneshot(request.body(Body::from("{}")).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
    }
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/pairing/status")
                .header("authorization", "Bearer owned-owner-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
}
