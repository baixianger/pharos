//! Exercise the actual serde DTOs and export samples for independent schema validation.
use pharos_api::{
    ChannelKanbanBoardResponse, ChannelKanbanCardView, CreateChannelKanbanCardRequest,
    UpdateChannelKanbanCardRequest,
};
use serde_json::{Value, json};

#[test]
fn real_dto_serialize_deserialize_and_optional_boundaries() {
    // Explicit literals intentionally omit `..` so DTO field additions break this test at compile time.
    let card = ChannelKanbanCardView {
        card_id: "card".into(),
        channel_id: "channel".into(),
        title: "Task".into(),
        status: "backlog".into(),
        assignee_member_id: Some("member".into()),
        session_id: Some("session".into()),
        blocker_reason: Some("reason".into()),
        position: 1,
        created_at_ms: 2,
        updated_at_ms: 3,
    };
    let board = ChannelKanbanBoardResponse {
        channel_id: "channel".into(),
        cards: vec![card.clone()],
    };
    let create = CreateChannelKanbanCardRequest {
        title: "Task".into(),
        status: Some("backlog".into()),
        assignee_member_id: Some("member".into()),
        session_id: Some("session".into()),
        blocker_reason: Some("reason".into()),
    };
    let update = UpdateChannelKanbanCardRequest {
        title: Some("Task".into()),
        status: Some("backlog".into()),
        assignee_member_id: Some("member".into()),
        session_id: Some("session".into()),
        blocker_reason: Some("reason".into()),
        position: Some(1),
    };
    let empty_card = ChannelKanbanCardView {
        assignee_member_id: None,
        session_id: None,
        blocker_reason: None,
        ..card.clone()
    };
    let empty_update = UpdateChannelKanbanCardRequest::default();
    let values = vec![
        json!({"schema":"ChannelKanbanCard","body":serde_json::to_value(&card).unwrap()}),
        json!({"schema":"ChannelKanbanCard","body":serde_json::to_value(&empty_card).unwrap()}),
        json!({"schema":"ChannelKanbanBoard","body":serde_json::to_value(&board).unwrap()}),
        json!({"schema":"CreateChannelKanbanCardRequest","body":serde_json::to_value(&create).unwrap()}),
        json!({"schema":"UpdateChannelKanbanCardRequest","body":serde_json::to_value(&update).unwrap()}),
        json!({"schema":"UpdateChannelKanbanCardRequest","body":serde_json::to_value(&empty_update).unwrap()}),
    ];
    assert_eq!(
        serde_json::from_value::<CreateChannelKanbanCardRequest>(json!({"title":"Task"}))
            .unwrap()
            .status,
        None
    );
    let nulls=serde_json::from_value::<UpdateChannelKanbanCardRequest>(json!({"title":null,"status":null,"sessionId":null,"assigneeMemberId":null,"blockerReason":null,"position":null})).unwrap();
    assert_eq!(nulls, empty_update);
    assert!(serde_json::from_value::<CreateChannelKanbanCardRequest>(json!({})).is_err());
    assert!(
        serde_json::from_value::<UpdateChannelKanbanCardRequest>(json!({"position":"1"})).is_err()
    );
    assert!(
        serde_json::from_value::<UpdateChannelKanbanCardRequest>(json!({"position":1.0})).is_err()
    );
    for field in [
        "title",
        "status",
        "assigneeMemberId",
        "sessionId",
        "blockerReason",
    ] {
        let mut payload = json!({"title":"Task"});
        payload[field] = json!([]);
        assert!(
            serde_json::from_value::<CreateChannelKanbanCardRequest>(payload).is_err(),
            "create {field}"
        );
        let mut payload = json!({});
        payload[field] = json!([]);
        assert!(
            serde_json::from_value::<UpdateChannelKanbanCardRequest>(payload).is_err(),
            "update {field}"
        );
    }
    let mut null_create = json!({"title":"Task"});
    for field in ["status", "assigneeMemberId", "sessionId", "blockerReason"] {
        null_create[field] = Value::Null;
    }
    let null_create: CreateChannelKanbanCardRequest = serde_json::from_value(null_create).unwrap();
    assert_eq!(null_create.status, None);
    assert_eq!(null_create.assignee_member_id, None);
    assert_eq!(null_create.session_id, None);
    assert_eq!(null_create.blocker_reason, None);
    let object = values[0]["body"].as_object().unwrap();
    let required = [
        "cardId",
        "channelId",
        "title",
        "status",
        "assigneeMemberId",
        "sessionId",
        "blockerReason",
        "position",
        "createdAtMs",
        "updatedAtMs",
    ];
    assert_eq!(object.len(), required.len());
    assert!(required.iter().all(|key| object.contains_key(*key)));
    let none = values[1]["body"].as_object().unwrap();
    assert!(
        ["assigneeMemberId", "sessionId", "blockerReason"]
            .iter()
            .all(|key| !none.contains_key(*key))
    );
    if let Ok(path) = std::env::var("PHAROS_KANBAN_DTO_SAMPLES") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&Value::Array(values)).unwrap(),
        )
        .unwrap();
    }
}
