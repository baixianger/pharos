//! Phase 3b: real dsh capture fixtures → ordered `TurnPart` lists.
//!
//! Fixtures under `tests/fixtures/phase3b/` are trimmed **real** journal records
//! (selected by `seq` from the captured
//! `session-fd9a461c-ebf4-4e1b-83c4-421c320316cb` journal; no payload is
//! invented, only whole records are selected). The `expected-*.json` files are
//! the cross-language contract output of the same mapping (see
//! `work/phase-3b/expected-parts/`); they are generated from the same real
//! records, so a mapper drift in either language fails here.

use pharos_adapter_dsh::{TurnRecord, TurnStatus, parse_turns, peek_open_turn};
use pharos_api::{ToolCallStatus, TurnPart};
use serde_json::Value;

fn fixture_records(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/tests/fixtures/phase3b/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("read real capture fixture {path}: {error}");
    });
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("fixture line is one JSON record"))
        .collect()
}

fn expected_json(name: &str) -> Value {
    let path = format!(
        "{}/tests/fixtures/phase3b/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read expected fixture {path}: {error}")),
    )
    .expect("expected fixture is JSON")
}

fn status_name(status: TurnStatus) -> &'static str {
    match status {
        TurnStatus::InProgress => "inProgress",
        TurnStatus::Completed => "completed",
        TurnStatus::Failed => "failed",
        TurnStatus::Interrupted => "interrupted",
        TurnStatus::Unknown => "unknown",
    }
}

/// Assert the parsed turns equal the committed cross-language expectation,
/// including every optional part field (exact JSON, so a dropped `meta`, a
/// re-serialized `input` string or an invented field fails).
fn assert_turns_match_expected(turns: &[TurnRecord], expected: &Value) {
    let expected_turns = expected["turns"]
        .as_array()
        .expect("expected fixture has turns");
    assert_eq!(turns.len(), expected_turns.len());
    for (turn, expected) in turns.iter().zip(expected_turns.iter()) {
        assert_eq!(
            serde_json::json!(turn.number),
            expected["turnNumber"],
            "turn number"
        );
        assert_eq!(
            status_name(turn.status),
            expected["status"].as_str().unwrap(),
            "turn {} status",
            turn.number
        );
        assert_eq!(
            turn.raw_status,
            expected["rawStatus"].as_str().unwrap(),
            "turn {} raw status",
            turn.number
        );
        assert_eq!(
            serde_json::json!(turn.vendor_error),
            expected["vendorError"],
            "turn {} vendor error",
            turn.number
        );
        assert_eq!(
            turn.assistant_text,
            expected["assistantText"].as_str().unwrap(),
            "turn {} assistant text",
            turn.number
        );
        assert_eq!(
            serde_json::to_value(&turn.parts).unwrap(),
            expected["parts"],
            "turn {} parts",
            turn.number
        );
    }
}

#[test]
fn real_capture_bash_turn_has_exit_code_output_and_provider_meta() {
    let turns = parse_turns(&fixture_records("bash-turn"));
    assert_eq!(turns.len(), 1);
    assert_turns_match_expected(&turns, &expected_json("expected-bash-turn.json"));

    // Explicit semantic anchors on top of the exact JSON contract.
    let parts = &turns[0].parts;
    let user_text = match &parts[0] {
        TurnPart::UserText { text } => text,
        other => panic!("expected userText first, got {other:?}"),
    };
    assert!(user_text.starts_with("Create hello.txt containing the text hi."));
    assert!(matches!(&parts[1], TurnPart::Step { step: 1 }));
    let bash = parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name,
                status,
                input,
                output,
                exit_code,
                meta,
                ..
            } if name.as_str() == "bash" => Some((status, input, output, exit_code, meta)),
            _ => None,
        })
        .expect("bash tool call part");
    assert_eq!(*bash.0, ToolCallStatus::Completed);
    // Raw JSON arguments string: exactly what the provider produced, not
    // re-parsed into a Value.
    assert_eq!(
        bash.1.as_deref(),
        Some(
            r#"{"command":"pwd && ls -la","description":"Show working directory and list files"}"#
        )
    );
    assert!(
        bash.2
            .as_deref()
            .is_some_and(|output| output.contains("total 32")),
        "verbatim bash output: {:?}",
        bash.2
    );
    assert_eq!(*bash.3, Some(0), "bash exit code from job/settled");
    assert_eq!(
        bash.4.as_ref().and_then(|meta| meta.get("cwd")),
        Some(&serde_json::json!(
            "/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/scratch/ws"
        )),
        "dsh tool/result meta is forwarded verbatim"
    );
}

#[test]
fn real_capture_read_and_edit_parts_preserve_read_card_and_fs_diff_meta() {
    let turns = parse_turns(&fixture_records("read-edit-turn"));
    assert_eq!(turns.len(), 1);
    assert_turns_match_expected(&turns, &expected_json("expected-read-edit-turn.json"));

    let parts = &turns[0].parts;
    // Failed read (real provider error) keeps its error code.
    let failed_read = parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name,
                status,
                error,
                ..
            } if name.as_str() == "read" && *status == ToolCallStatus::Failed => {
                Some(error.clone())
            }
            _ => None,
        })
        .expect("failed read part");
    assert_eq!(failed_read.as_deref(), Some("FS_NOT_FOUND"));

    // Successful read carries dsh's read-card meta verbatim.
    let read_meta = parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name, status, meta, ..
            } if name.as_str() == "read" && *status == ToolCallStatus::Completed => meta.clone(),
            _ => None,
        })
        .expect("completed read part meta");
    // Normalise the opaque meta once so the assertion does not depend on the
    // exact Option nesting the pattern inferred.
    let read_meta_json = serde_json::to_value(&read_meta).expect("read meta is JSON");
    assert_eq!(
        read_meta_json.get("path"),
        Some(&serde_json::json!(
            "/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/dsh-web/scratch/ws/notes.txt"
        ))
    );
    assert!(
        read_meta_json.get("lines").is_some(),
        "read-card lines meta"
    );

    // Edit diff lives in the provider's opaque meta (dsh gives old/new text,
    // not a unified patch), so `diff` stays absent and `meta.diffs` is intact.
    let edit = parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name,
                status,
                diff,
                meta,
                ..
            } if name.as_str() == "edit" => Some((status, diff, meta)),
            _ => None,
        })
        .expect("edit part");
    assert_eq!(*edit.0, ToolCallStatus::Completed);
    assert!(
        edit.1.is_none(),
        "dsh has no unified patch; diff stays None"
    );
    assert_eq!(
        edit.2
            .as_ref()
            .and_then(|meta| meta.get("diffs"))
            .and_then(|diffs| diffs.get(0))
            .and_then(|diff| diff.get("newText")),
        Some(&serde_json::json!(
            "notes for the right panel capture (edited)"
        ))
    );
}

#[test]
fn real_capture_aborted_turns_map_to_interrupted_with_turn_error() {
    let turns = parse_turns(&fixture_records("aborted-turns"));
    assert_eq!(turns.len(), 2);
    assert_turns_match_expected(&turns, &expected_json("expected-aborted-turns.json"));

    // Plan-mode injected context is not a user bubble; only "/plan" is.
    let aborted_plan = &turns[0];
    assert_eq!(aborted_plan.status, TurnStatus::Interrupted);
    assert_eq!(aborted_plan.raw_status, "aborted");
    assert!(matches!(
        &aborted_plan.parts[0],
        TurnPart::UserText { text } if text.as_str() == "/plan"
    ));
    let question = aborted_plan
        .parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name,
                status,
                output,
                error,
                ..
            } if name.as_str() == "ask_user_question" => {
                Some((status, output.clone(), error.clone()))
            }
            _ => None,
        })
        .expect("ask_user_question part");
    assert_eq!(*question.0, ToolCallStatus::Interrupted);
    assert_eq!(
        question.1.as_deref(),
        Some("Error: ask_user_question was aborted before the user answered")
    );
    assert_eq!(question.2.as_deref(), Some("ASK_ABORTED"));
    assert_eq!(
        aborted_plan.parts.last(),
        Some(&TurnPart::Error {
            code: Some("aborted".into()),
            message: "turn aborted: disposed".into(),
        })
    );

    // Killed bash job → interrupted tool call; turn error keeps the reason.
    let aborted_bash = &turns[1];
    assert_eq!(aborted_bash.status, TurnStatus::Interrupted);
    let killed = aborted_bash
        .parts
        .iter()
        .find_map(|part| match part {
            TurnPart::ToolCall {
                name,
                status,
                error,
                exit_code,
                ..
            } if name.as_str() == "bash" => Some((status, error.clone(), *exit_code)),
            _ => None,
        })
        .expect("bash part");
    assert_eq!(*killed.0, ToolCallStatus::Interrupted);
    assert_eq!(killed.1.as_deref(), Some("ABORTED"));
    assert!(killed.2.is_none(), "killed signal has no exit code");
    assert_eq!(
        aborted_bash.parts.last(),
        Some(&TurnPart::Error {
            code: Some("aborted".into()),
            message: "turn aborted: user".into(),
        })
    );
}

#[test]
fn open_journal_prefix_peeks_the_parse_so_far_turn() {
    let records = fixture_records("open-turn");
    let open = peek_open_turn(&records).expect("open turn");
    assert_eq!(open.turn_id, "turn_4");
    assert_eq!(open.status, TurnStatus::InProgress);
    let expected = expected_json("expected-open-turn.peek.json");
    assert_eq!(expected["turnId"], "turn_4");
    assert_eq!(
        serde_json::to_value(&open.parts).unwrap(),
        expected["parts"]
    );
    // The prefix ends after a completed read result: real partial state, and
    // the last tool call (read) is already completed while the turn is open.
    assert!(matches!(
        open.parts.last(),
        Some(TurnPart::ToolCall { name, status, .. })
            if name.as_str() == "read" && *status == ToolCallStatus::Completed
    ));
    // A closed journal has no open turn.
    assert!(peek_open_turn(&fixture_records("bash-turn")).is_none());
}

#[test]
fn transport_wrap_and_bare_journal_shapes_parse_identically() {
    let bare = fixture_records("bash-turn");
    let wrapped: Vec<Value> = bare
        .iter()
        .cloned()
        .map(|record| serde_json::json!({"type": "event", "event": record}))
        .collect();
    assert_eq!(parse_turns(&bare), parse_turns(&wrapped));
}
