use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
use pharos_http::{build_node_state, node_router, NodeOptions, SessionAdapterChoice};
use tower::ServiceExt;

#[tokio::test]
async fn owner_can_browse_directory_and_other_owner_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let identity = pharos_mesh::load_or_init_node_control(root.path(), "fixture").unwrap();
    let id = identity.device_id.clone();
    let state = build_node_state(NodeOptions { data_dir: root.path().into(), identity, session_adapter: SessionAdapterChoice::None }).unwrap();
    state.hosts.set_agent_override(&id, vec![]);
    let app = node_router(state);
    let path = root.path().to_str().unwrap();
    let encoded_path: String = path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let req = Request::builder().uri(format!("/api/v1/hosts/{id}/fs?path={encoded_path}")).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(body.get("entries").is_some());
    for suffix in ["agents", "fs", "worktrees"] {
        let req = Request::builder().uri(format!("/api/v1/hosts/not-owner/{suffix}")).body(Body::empty()).unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::NOT_FOUND);
    }
    assert!(std::process::Command::new("git").args(["init", "-q"]).arg(root.path()).status().unwrap().success());
    let req = Request::builder().uri(format!("/api/v1/hosts/{id}/worktrees?repoPath={encoded_path}")).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["worktrees"].as_array().unwrap().len(), 1);
    let req = Request::builder().method("POST").uri("/api/v1/sessions").header("content-type", "application/json")
        .body(Body::from(r#"{"hostId":"not-owner","workspacePath":"/"}"#)).unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::NOT_FOUND);
    let req = Request::builder().uri(format!("/api/v1/hosts/{id}/agents")).body(Body::empty()).unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
}
