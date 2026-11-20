use pharos_protocol::{host_session::*, session_config::*};

#[test]
fn config_query_requires_a_session_and_typed_response() {
    let mut request = HostSessionQueryRequest::session_config("owner-b", "native-session");
    assert!(request.validate().is_ok());
    request.session_id = None;
    assert!(request.validate().is_err());
    let response = HostSessionQueryResponse::new(
        "owner-b",
        HostSessionQueryKind::SessionConfig,
        HostSessionQueryData::Config {
            config: SessionConfigView::unsupported("native-session"),
        },
    );
    assert!(response.validate().is_ok());
    let mut mismatch = response.clone();
    mismatch.query_kind = HostSessionQueryKind::SessionHistory;
    assert!(mismatch.validate().is_err());
    let encoded = serde_json::to_value(&response).unwrap();
    assert_eq!(encoded["queryKind"], "sessionConfig");
    assert_eq!(encoded["data"]["type"], "config");
    assert_eq!(
        serde_json::from_value::<HostSessionQueryResponse>(encoded).unwrap(),
        response
    );
}

#[test]
fn control_response_cannot_replace_the_addressed_session() {
    let mut response = HostSessionActionResponse::new("action-1", "owner-b", "original-session");
    response.control = Some(SessionControlResponse {
        ok: true,
        session_id: "replacement-session".into(),
        status: "idle".into(),
    });
    assert!(response.validate().is_err());
    response.control.as_mut().unwrap().session_id = "original-session".into();
    assert!(response.validate().is_ok());
}

#[test]
fn additive_control_field_preserves_older_action_responses() {
    let older = serde_json::json!({"payloadVersion":pharos_protocol::host_session::ACTION_RESPONSE_VERSION,"actionId":"action-1","hostDeviceId":"owner-b","sessionId":"session-1"});
    let response: HostSessionActionResponse = serde_json::from_value(older.clone()).unwrap();
    assert!(response.control.is_none());
    assert!(response.validate().is_ok());
    assert_eq!(serde_json::to_value(response).unwrap(), older);
    let revive = HostSessionActionPayload::Revive;
    assert!(revive.validate().is_ok());
    assert_eq!(
        serde_json::to_value(revive).unwrap(),
        serde_json::json!({"type":"revive"})
    );
}
