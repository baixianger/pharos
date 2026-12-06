//! Enabling the mesh decorator must preserve the owning local service.
use pharos_api::{SendSessionMessageRequest, SessionActivityStatus};
use pharos_http::{
    EventBus, FakeSessionService, SessionService,
    services::{RemoteSessionMergedService, SessionConfigPatch},
};
use std::sync::Arc;

#[tokio::test]
async fn mesh_composition_does_not_make_dead_local_interactions_answerable() {
    let root = tempfile::tempdir().unwrap();
    let local = pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path()))
        .unwrap()
        .sessions;
    assert!(!local.has_live_interaction("absent-live-question").await);
    let service = RemoteSessionMergedService::new(local, vec![]).unwrap();
    assert!(
        !service.has_live_interaction("absent-live-question").await,
        "mesh composition must preserve dead interaction state"
    );
}

#[tokio::test]
async fn mesh_composition_preserves_local_config_lifecycle_and_attachments() {
    let local = Arc::new(FakeSessionService::new(EventBus::new(8)));
    let service = RemoteSessionMergedService::new(local.clone(), vec![]).unwrap();
    let id = "fake-session-1";
    assert_eq!(
        service.session_config(id).await.unwrap(),
        local.session_config(id).await.unwrap(),
        "paired composition must preserve local config"
    );
    let updated = service
        .update_session_config(
            id,
            SessionConfigPatch {
                model: Some("local-test-model".into()),
                mode: None,
                reasoning_effort: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.model.as_deref(), Some("local-test-model"));
    service.stop_session(id).await.unwrap();
    assert_eq!(
        local.get_session(id).await.unwrap().status,
        SessionActivityStatus::Stopped
    );
    service.revive_session(id).await.unwrap();
    assert_eq!(
        local.get_session(id).await.unwrap().status,
        SessionActivityStatus::Idle
    );
    let turn = service
        .send_message_with_attachments(
            id,
            SendSessionMessageRequest {
                text: "local attachment message".into(),
                request_id: Some("local-once".into()),
            },
            vec!["owned-attachment".into()],
        )
        .await
        .unwrap();
    assert_eq!(turn.session_id, id);
    assert_eq!(local.list_history(id).await.unwrap().len(), 1);
    let before_refusals = local.get_session(id).await.unwrap();
    for remote in ["peer:unpaired:fake-session-1", "peer:"] {
        assert!(service.session_config(remote).await.is_err());
        assert!(service.stop_session(remote).await.is_err());
        assert!(service.revive_session(remote).await.is_err());
    }
    assert_eq!(local.get_session(id).await.unwrap(), before_refusals);
}
