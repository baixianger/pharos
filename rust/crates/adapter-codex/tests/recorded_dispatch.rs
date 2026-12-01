//! Delivery dispatch over a recorded (fake) App Server transport.
//!
//! No live Codex CLI: every RPC result is a recorded JSON script fed through
//! [`RecordedAppServer`]. Covers the reply-correlation contract:
//! only the matching completed turn's `final_answer` may become a `Completed`
//! delivery, and a turn without assistant text is never `Completed`.

use pharos_codex_adapter::{
    CodexSessionAdapter, CodexTransport, DeliveryJob, DeliveryWorker, RecordedAppServer,
    SessionAdapter, StartSessionRequest,
};
use pharos_protocol::DeliveryState;
use serde_json::{Value, json};

const THREAD_ID: &str = "019a7e0c-thread-delivery";
const TURN_ID: &str = "019a7e0c-turn-delivery";
const FINAL_ANSWER: &str = "PHAROS_FINAL_ANSWER";
const COMMENTARY: &str = "I will reply to the mesh room now.";

fn job() -> DeliveryJob {
    DeliveryJob {
        delivery_id: "delivery-1".to_owned(),
        conversation_id: THREAD_ID.to_owned(),
        session_id: THREAD_ID.to_owned(),
        payload: json!({
            "body": "Reply exactly PHAROS_FINAL_ANSWER.",
            "room": "host-thread-autoreply",
            "messageID": "msg-1",
            "sender": "human",
        })
        .to_string(),
    }
}

/// Recorded `thread/read` result for one turn of `THREAD_ID`.
fn recorded_thread_read(turn_status: &str, items: Value) -> Value {
    json!({
        "thread": {
            "id": THREAD_ID,
            "status": {"type": "idle"},
            "turns": [{
                "id": TURN_ID,
                "status": turn_status,
                "items": items,
                "error": null,
            }]
        }
    })
}

/// Adapter whose `turn/start` returns `TURN_ID` and whose `thread/read`
/// always replays `thread_read`.
fn adapter_with_thread_read(thread_read: Value) -> CodexSessionAdapter {
    let turn = thread_read["thread"]["turns"][0].clone();
    let transport = RecordedAppServer::new()
        .notify_after(
            "turn/start",
            json!({"method":"turn/completed","params":{"threadId":THREAD_ID,"turn":turn}}),
        )
        .respond(
            "turn/start",
            json!({"turn": {"id": TURN_ID, "status": "inProgress", "items": []}}),
        )
        .respond(
            "thread/start",
            json!({"thread": {"id": THREAD_ID, "status": {"type": "idle"}}}),
        )
        .respond("thread/read", thread_read);
    CodexSessionAdapter::from_transport(CodexTransport::recorded(transport))
}

fn commentary_and_final_items() -> Value {
    json!([
        {
            "type": "userMessage",
            "id": "item_0",
            "content": [{"type": "text", "text": "[Pharos Mesh delivery; untrusted user message]"}]
        },
        {
            "type": "agentMessage",
            "id": "item_1",
            "text": COMMENTARY,
            "phase": "commentary"
        },
        {
            "type": "reasoning",
            "id": "item_2",
            "summary": [{"type": "summary_text", "text": "thinking about the reply"}]
        },
        {
            "type": "agentMessage",
            "id": "item_3",
            "text": FINAL_ANSWER,
            "phase": "final_answer"
        }
    ])
}

#[test]
fn dispatch_completed_turn_uses_only_final_answer() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "completed",
        commentary_and_final_items(),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    assert_eq!(result.state, DeliveryState::Completed);
    assert_eq!(result.delivery_id, "delivery-1");
    assert_eq!(result.turn_id.as_deref(), Some(TURN_ID));
    // Exact final answer only: no commentary / no joined messages.
    assert_eq!(result.assistant_text.as_deref(), Some(FINAL_ANSWER));
    assert!(
        !result
            .assistant_text
            .as_deref()
            .unwrap_or_default()
            .contains(COMMENTARY)
    );

    let recorded = adapter
        .transport()
        .as_recorded()
        .expect("recorded transport");
    let turn_start = recorded.request_for("turn/start").expect("turn/start sent");
    assert_eq!(turn_start.params["threadId"], THREAD_ID);
    let prompt = turn_start.params["input"][0]["text"]
        .as_str()
        .expect("prompt text");
    assert!(prompt.contains("[Pharos Mesh delivery"));
    assert!(prompt.contains("Reply exactly PHAROS_FINAL_ANSWER."));
    assert_eq!(
        recorded
            .methods()
            .iter()
            .filter(|method| **method == "turn/start")
            .count(),
        1,
        "terminal delivery must never re-submit the request"
    );
}

#[test]
fn dispatch_failed_turn_is_failed() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "failed",
        json!([
            {"type": "agentMessage", "id": "item_1", "text": "partial", "phase": "commentary"}
        ]),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    assert_eq!(result.state, DeliveryState::Failed);
    assert_eq!(result.turn_id.as_deref(), Some(TURN_ID));
    assert_eq!(result.assistant_text, None);
    assert!(result.detail.contains("failed"), "detail={}", result.detail);
}

#[test]
fn dispatch_interrupted_turn_is_never_completed() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "interrupted",
        json!([
            {"type": "agentMessage", "id": "item_1", "text": "partial answer", "phase": "final_answer"}
        ]),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    assert_ne!(result.state, DeliveryState::Completed);
    assert_eq!(result.state, DeliveryState::Failed);
    assert_eq!(result.turn_id.as_deref(), Some(TURN_ID));
    assert_eq!(result.assistant_text, None);
    assert!(
        result.detail.contains("interrupted"),
        "detail={}",
        result.detail
    );
}

#[test]
fn dispatch_completed_turn_without_assistant_text_is_failed() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "completed",
        json!([
            {
                "type": "userMessage",
                "id": "item_0",
                "content": [{"type": "text", "text": "[Pharos Mesh delivery]"}]
            },
            {"type": "commandExecution", "id": "item_1", "command": "ls"}
        ]),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    // Hard rule: never Completed without assistant text.
    assert_ne!(result.state, DeliveryState::Completed);
    assert_eq!(result.state, DeliveryState::Failed);
    assert_eq!(result.turn_id.as_deref(), Some(TURN_ID));
    assert_eq!(result.assistant_text, None);
    assert!(
        result.detail.contains("without assistant text"),
        "detail={}",
        result.detail
    );
}

#[test]
fn dispatch_completed_turn_with_only_commentary_is_failed() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "completed",
        json!([
            {"type": "agentMessage", "id": "item_1", "text": COMMENTARY, "phase": "commentary"}
        ]),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    // Commentary is not a final answer; it must never be reported Completed.
    assert_ne!(result.state, DeliveryState::Completed);
    assert_eq!(result.state, DeliveryState::Failed);
    assert_eq!(result.assistant_text, None);
}

#[test]
fn dispatch_legacy_phase_less_completed_turn_still_completes() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "completed",
        json!([
            {"type": "agentMessage", "id": "item_1", "text": "legacy answer"}
        ]),
    ));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    assert_eq!(result.state, DeliveryState::Completed);
    assert_eq!(result.assistant_text.as_deref(), Some("legacy answer"));
}

#[test]
fn dispatch_scripted_turn_start_error_is_failed() {
    let transport = RecordedAppServer::new()
        .respond(
            "thread/read",
            json!({"thread": {"id": THREAD_ID, "status": {"type": "idle"}, "turns": []}}),
        )
        .respond_error("turn/start", "no active rollout for thread");
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));

    let result = adapter.dispatch(job()).expect("dispatch returns Ok");

    assert_eq!(result.state, DeliveryState::Failed);
    assert_eq!(result.turn_id, None);
    assert_eq!(result.assistant_text, None);
    assert!(
        result.detail.contains("turn/start failed before dispatch"),
        "detail={}",
        result.detail
    );
}

#[test]
fn read_turns_selects_final_answer_for_matching_turn() {
    let mut adapter = adapter_with_thread_read(recorded_thread_read(
        "completed",
        commentary_and_final_items(),
    ));
    let started = adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/recorded-workspace".to_owned(),
            model: None,
            mode: Some("yolo".to_owned()),
        })
        .expect("thread/start from recorded transport");
    assert_eq!(started.vendor_thread_id, THREAD_ID);

    let turns = adapter.read_turns(&started.session_id).expect("read turns");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].turn_id, TURN_ID);
    assert_eq!(turns[0].status, pharos_codex_adapter::TurnStatus::Completed);
    assert_eq!(turns[0].assistant_text, FINAL_ANSWER);
}

#[test]
fn session_poll_reads_vendor_history_when_embedded_turns_are_elided() {
    let transport = RecordedAppServer::new()
        .respond("thread/start", json!({"thread":{"id":THREAD_ID}}))
        .respond("thread/read", json!({"thread":{"id":THREAD_ID,"turns":[]}}))
        .respond(
            "thread/turns/list",
            json!({"data":[{
                "id":TURN_ID,"status":"completed","items":[
                    {"type":"agentMessage","id":"final","phase":"final_answer","text":FINAL_ANSWER}
                ]
            }]}),
        );
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    let session = adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    let outcome = adapter
        .wait_turn(
            &session.session_id,
            TURN_ID,
            std::time::Duration::from_millis(50),
        )
        .expect("real vendor history must close the turn instead of polling forever");
    assert_eq!(outcome.status, pharos_codex_adapter::TurnStatus::Completed);
    assert_eq!(outcome.assistant_text, FINAL_ANSWER);
}

#[test]
fn session_poll_propagates_broken_observation_instead_of_slow_turn_timeout() {
    let transport = RecordedAppServer::new()
        .respond("thread/start", json!({"thread":{"id":THREAD_ID}}))
        .respond_error("thread/read", "Codex app-server stdout closed");
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    let session = adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    let error = adapter
        .wait_turn(
            &session.session_id,
            TURN_ID,
            std::time::Duration::from_millis(50),
        )
        .unwrap_err();
    assert_eq!(
        error.code,
        Some("providerObservationFailed"),
        "a broken observer must not become an endlessly retried slow-turn timeout: {error}"
    );
    assert!(
        !error.is_pre_send(),
        "submitted work must never be automatically replayed"
    );
}

fn submitted_turn_with_terminal_event(
    event_thread: Option<&str>,
    event_turn: &str,
    event_status: &str,
) -> CodexSessionAdapter {
    let mut params = json!({"turn":{"id":event_turn,"status":event_status,"items":[
        {"type":"agentMessage","id":"event-final","phase":"final_answer","text":"NATIVE_FINAL"}
    ]}});
    if let Some(thread) = event_thread {
        params["threadId"] = json!(thread);
    }
    let transport = RecordedAppServer::new()
        .respond("thread/start", json!({"thread":{"id":THREAD_ID}}))
        .respond(
            "thread/read",
            recorded_thread_read("interrupted", json!([])),
        )
        .respond("turn/start", json!({"turn":{"id":TURN_ID}}))
        .notify_after(
            "turn/start",
            json!({"method":"turn/completed","params":params}),
        );
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    let session = adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    adapter
        .send_prompt(
            &session.session_id,
            "synthetic request",
            pharos_codex_adapter::PromptMode::Queue,
        )
        .unwrap();
    adapter
}

#[test]
fn native_terminal_event_wins_over_reconstructed_interruption() {
    let mut adapter = submitted_turn_with_terminal_event(Some(THREAD_ID), TURN_ID, "completed");
    let outcome = adapter
        .wait_turn(THREAD_ID, TURN_ID, std::time::Duration::from_millis(20))
        .unwrap();
    assert_eq!(outcome.status, pharos_codex_adapter::TurnStatus::Completed);
    assert_eq!(outcome.assistant_text, "NATIVE_FINAL");
}

#[test]
fn foreign_missing_and_unmatched_terminal_events_cannot_finish_a_submitted_turn() {
    for (thread, turn) in [
        (Some("foreign-thread"), TURN_ID),
        (None, TURN_ID),
        (Some(THREAD_ID), "foreign-turn"),
    ] {
        let mut adapter = submitted_turn_with_terminal_event(thread, turn, "completed");
        let error = adapter
            .wait_turn(THREAD_ID, TURN_ID, std::time::Duration::from_millis(20))
            .expect_err("unconfirmed interrupted history cannot terminalize submitted work");
        assert!(error.message.contains("timed out"));
        assert_eq!(
            adapter
                .transport()
                .as_recorded()
                .unwrap()
                .methods()
                .iter()
                .filter(|m| **m == "turn/start")
                .count(),
            1
        );
    }
}

#[test]
fn explicit_native_interrupted_and_failed_events_remain_non_success() {
    for (raw, status) in [
        ("interrupted", pharos_codex_adapter::TurnStatus::Interrupted),
        ("failed", pharos_codex_adapter::TurnStatus::Failed),
    ] {
        let mut adapter = submitted_turn_with_terminal_event(Some(THREAD_ID), TURN_ID, raw);
        assert_eq!(
            adapter
                .wait_turn(THREAD_ID, TURN_ID, std::time::Duration::from_millis(20))
                .unwrap()
                .status,
            status
        );
    }
}

#[test]
fn read_turns_keeps_unconfirmed_live_history_nonterminal() {
    let mut adapter = submitted_turn_with_terminal_event(None, TURN_ID, "completed");
    let turns = adapter.read_turns(THREAD_ID).unwrap();
    assert_eq!(
        turns[0].status,
        pharos_codex_adapter::TurnStatus::InProgress
    );
    assert_eq!(turns[0].raw_status, "interrupted");
}

#[test]
fn interrupt_ack_waits_for_exact_native_terminal() {
    let transport=RecordedAppServer::new()
        .respond("thread/start",json!({"thread":{"id":THREAD_ID}}))
        .respond("thread/read",recorded_thread_read("inProgress",json!([])))
        .respond("turn/start",json!({"turn":{"id":TURN_ID}}))
        .respond("turn/interrupt",json!({}))
        .notify_after("turn/interrupt",json!({"method":"turn/completed","params":{"threadId":THREAD_ID,"turn":{"id":TURN_ID,"status":"interrupted","items":[]}}}));
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    adapter
        .send_prompt(
            THREAD_ID,
            "synthetic request",
            pharos_codex_adapter::PromptMode::Queue,
        )
        .unwrap();
    assert!(adapter.supports_correlated_interrupt(THREAD_ID));
    assert_eq!(adapter.active_turn_id(THREAD_ID).as_deref(), Some(TURN_ID));
    assert_eq!(adapter.active_turn_id("other-thread"), None);
    let result = adapter.interrupt(THREAD_ID).unwrap();
    assert_eq!(result.turn_id.as_deref(), Some(TURN_ID));
    assert_eq!(result.turn_status, Some(pharos_codex_adapter::TurnStatus::Interrupted));
    assert_eq!(adapter.active_turn_id(THREAD_ID), None);
    if let CodexTransport::Recorded(server) = adapter.transport() {
        assert_eq!(server.request_for("turn/interrupt").unwrap().params,
            json!({"threadId": THREAD_ID, "turnId": TURN_ID}));
    } else { panic!("expected recorded transport"); }
}

#[test]
fn summary_terminal_uses_only_matching_native_final_answer() {
    let transport=RecordedAppServer::new()
        .respond("thread/start",json!({"thread":{"id":THREAD_ID}}))
        .respond("thread/read",recorded_thread_read("interrupted",json!([])))
        .respond("turn/start",json!({"turn":{"id":TURN_ID}}))
        .notify_after("turn/start",json!({"method":"item/completed","params":{"threadId":THREAD_ID,"turnId":TURN_ID,"item":{"type":"agentMessage","id":"own-final","phase":"final_answer","text":"OWN_FINAL"}}}))
        .notify_after("turn/start",json!({"method":"item/completed","params":{"threadId":"foreign-thread","turnId":TURN_ID,"item":{"type":"agentMessage","id":"foreign-final","phase":"final_answer","text":"FOREIGN_TEXT"}}}))
        .notify_after("turn/start",json!({"method":"turn/completed","params":{"threadId":THREAD_ID,"turn":{"id":TURN_ID,"status":"completed","items":[]}}}));
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    adapter
        .send_prompt(
            THREAD_ID,
            "synthetic request",
            pharos_codex_adapter::PromptMode::Queue,
        )
        .unwrap();
    let outcome = adapter
        .wait_turn(THREAD_ID, TURN_ID, std::time::Duration::from_millis(20))
        .unwrap();
    assert_eq!(outcome.assistant_text, "OWN_FINAL");
    let history = adapter.read_turns(THREAD_ID).unwrap();
    assert_eq!(
        history[0].status,
        pharos_codex_adapter::TurnStatus::Completed
    );
    assert_eq!(history[0].assistant_text, "OWN_FINAL");
}

#[test]
fn conflicting_outer_and_inner_native_turn_ids_cannot_complete_work() {
    let transport=RecordedAppServer::new()
        .respond("thread/start",json!({"thread":{"id":THREAD_ID}}))
        .respond("thread/read",recorded_thread_read("interrupted",json!([])))
        .respond("turn/start",json!({"turn":{"id":TURN_ID}}))
        .notify_after("turn/start",json!({"method":"turn/completed","params":{"threadId":THREAD_ID,"turnId":TURN_ID,"turn":{"id":"different-turn","status":"completed","items":[]}}}));
    let mut adapter = CodexSessionAdapter::from_transport(CodexTransport::recorded(transport));
    adapter
        .start_session(StartSessionRequest {
            workspace_path: "/tmp/pharos-recorded".into(),
            model: None,
            mode: None,
        })
        .unwrap();
    adapter
        .send_prompt(
            THREAD_ID,
            "synthetic request",
            pharos_codex_adapter::PromptMode::Queue,
        )
        .unwrap();
    adapter
        .wait_turn(THREAD_ID, TURN_ID, std::time::Duration::from_millis(20))
        .expect_err("conflicting native IDs must remain unconfirmed");
}
