//! Golden native-frame replay tests (t256u part 1).
//!
//! Every fixture under `tests/fixtures/providers/<provider>/<cli-version>/` is a
//! **real captured native frame** (see each dir's `manifest.json` + `SOURCE.md`
//! for provenance). These tests replay each frame through the same mappers the
//! web session layer uses, in the normal `cargo test --workspace` gates:
//!
//! - inbound `map_question_inbound` / `map_approval_inbound` must yield the
//!   normalized Pharos contract (kind, option ids/labels, secret flag,
//!   disposition/correlation), and
//! - outbound `map_outbound` / `map_approval_outbound` must yield the exact
//!   native reply envelope the provider accepts (no invented fields).
//!
//! A provider with no real captured frame has only a `PENDING.md`; this test
//! asserts that intent and never invents a frame. Hand-written schema
//! examples are unit tests (`src/provider_questions.rs`), not goldens.

use std::fs;
use std::path::{Path, PathBuf};

use pharos_api::{QuestionAnswerDisposition, QuestionInputKind};
use pharos_hitl::{
    QuestionProvider, QuestionnaireAnswer, is_simple_form, map_approval_inbound,
    map_approval_outbound, map_outbound, map_question_inbound, question_kinds,
};
use serde_json::{Value, json};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers")
}

fn fixture(provider: &str, version: &str, file: &str) -> Value {
    let path = fixtures_root().join(provider).join(version).join(file);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read golden fixture {}: {error}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", path.display()))
}

fn answer(question_id: &str, selected: &[&str], text: Option<&str>) -> QuestionnaireAnswer {
    QuestionnaireAnswer {
        question_id: question_id.to_owned(),
        selected: selected.iter().map(|label| (*label).to_owned()).collect(),
        text: text.map(str::to_owned),
    }
}

/// The real dsh 0.2.2-rc.1 capture: one authentic `user-questions/request`
/// waterfall containing three questions — free-text `api_key` (a dummy value,
/// explicitly **not** a secret), single-choice `config_format`, and
/// multi-select `features`. The single batch frame is replayed as-is (it is not
/// split into synthetic standalone frames); the individual question kinds are
/// asserted as projections.
#[test]
fn dsh_question_batch_golden_replays() {
    let frame = fixture("dsh", "0.2.2-rc.1", "question-batch.json");

    // Provenance-bearing authentic payload.
    assert_eq!(frame["type"], "waterfall");
    assert_eq!(frame["event"], "user-questions/request");
    assert_eq!(frame["eventId"], "79e47121-02b6-4988-88a0-e61cc7a76379");
    assert_eq!(
        frame["agentId"],
        "session-a00e0d8d-2153-47fb-9501-6874726ce02c"
    );
    let raw_questions = frame["request"]["questions"]
        .as_array()
        .expect("real batch has questions[]");
    assert_eq!(raw_questions.len(), 3);
    assert_eq!(raw_questions[0]["id"], "api_key");
    assert!(raw_questions[0].get("options").is_none());
    assert!(raw_questions[0].get("multiSelect").is_none());
    assert!(raw_questions[0].get("isSecret").is_none());
    assert_eq!(raw_questions[1]["id"], "config_format");
    assert_eq!(
        raw_questions[1]["options"][0]["label"],
        "json (Recommended)"
    );
    assert_eq!(raw_questions[2]["id"], "features");
    assert_eq!(raw_questions[2]["multiSelect"], true);

    // Inbound: normalized contract.
    let mapped = map_question_inbound(QuestionProvider::Dsh, &frame, "golden-session")
        .expect("real dsh question batch maps");
    assert_eq!(mapped.provider, QuestionProvider::Dsh);
    assert_eq!(mapped.native_method, "user-questions/request");
    assert_eq!(
        mapped.request.request_id, "79e47121-02b6-4988-88a0-e61cc7a76379",
        "request id is the real waterfall eventId"
    );
    assert!(is_simple_form(&mapped.request));
    assert_eq!(
        question_kinds(&mapped.request),
        vec![
            QuestionInputKind::FreeText,
            QuestionInputKind::SingleChoice,
            QuestionInputKind::MultiSelect,
        ]
    );

    let questions = &mapped.request.questions;
    assert_eq!(questions[0].id, "api_key");
    assert_eq!(questions[0].header.as_deref(), Some("TEST_API_KEY"));
    assert!(questions[0].options.is_empty());
    assert!(questions[0].allow_free_text);
    assert!(!questions[0].secret, "dsh has no secret question field");
    assert!(!questions[0].multi_select);

    assert_eq!(questions[1].id, "config_format");
    assert_eq!(
        questions[1]
            .options
            .iter()
            .map(|option| option.label.as_str())
            .collect::<Vec<_>>(),
        vec!["json (Recommended)", "toml"]
    );
    assert!(!questions[1].multi_select);
    assert!(!questions[1].secret);

    assert_eq!(questions[2].id, "features");
    assert_eq!(
        questions[2]
            .options
            .iter()
            .map(|option| option.label.as_str())
            .collect::<Vec<_>>(),
        vec!["greeting", "timestamp", "verbose-log"]
    );
    assert!(questions[2].multi_select);
    assert!(!questions[2].secret);
    assert!(questions.iter().all(|question| !question.secret));

    // Outbound: real dsh waterfall result. `id` is the waterfall eventId; the
    // body is `{answers:[{id,selected,custom?}]}` with no decision vocabulary.
    let answered = map_outbound(
        QuestionProvider::Dsh,
        &mapped.request.native,
        questions,
        &[
            answer("api_key", &[], Some("dummy-test-value")),
            answer("config_format", &["json (Recommended)"], None),
            answer("features", &["greeting", "timestamp"], None),
        ],
        QuestionAnswerDisposition::Answered,
    );
    assert_eq!(answered["id"], "79e47121-02b6-4988-88a0-e61cc7a76379");
    let answers = answered["result"]["answers"]
        .as_array()
        .expect("dsh answers array");
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0]["id"], "api_key");
    assert_eq!(answers[0]["selected"], json!([]));
    assert_eq!(answers[0]["custom"], "dummy-test-value");
    assert_eq!(answers[1]["id"], "config_format");
    assert_eq!(answers[1]["selected"], json!(["json (Recommended)"]));
    assert_eq!(answers[2]["id"], "features");
    assert_eq!(answers[2]["selected"], json!(["greeting", "timestamp"]));
    assert!(
        answered["result"].get("decision").is_none(),
        "questions must never carry the approval decision envelope"
    );
    assert!(
        answered["result"].get("multiSelect").is_none(),
        "the reply must not invent a multiSelect field"
    );

    let skipped = map_outbound(
        QuestionProvider::Dsh,
        &mapped.request.native,
        questions,
        &[],
        QuestionAnswerDisposition::Skipped,
    );
    assert_eq!(skipped["result"]["answers"], json!([]));

    for disposition in [
        QuestionAnswerDisposition::Cancelled,
        QuestionAnswerDisposition::TimedOut,
    ] {
        let dismissed = map_outbound(
            QuestionProvider::Dsh,
            &mapped.request.native,
            questions,
            &[],
            disposition,
        );
        assert_eq!(dismissed["result"]["cancelled"], true);
    }

    // The real adapter wraps the mapper reply in the `$events/result` body; lock
    // that envelope from the golden correlation values, not a fabricated id.
    let body = pharos_adapter_dsh::dsh_event_result_body(
        &json!("79e47121-02b6-4988-88a0-e61cc7a76379"),
        &json!("client-golden-1"),
        &answered,
    )
    .expect("real dsh result body");
    assert_eq!(body["clientId"], "client-golden-1");
    assert_eq!(body["eventId"], "79e47121-02b6-4988-88a0-e61cc7a76379");
    assert_eq!(body["outcome"]["kind"], "result");
    assert_eq!(
        body["outcome"]["value"]["answers"][2]["selected"],
        json!(["greeting", "timestamp"])
    );
    let dismissed = map_outbound(
        QuestionProvider::Dsh,
        &mapped.request.native,
        questions,
        &[],
        QuestionAnswerDisposition::Cancelled,
    );
    let cancelled_body = pharos_adapter_dsh::dsh_event_result_body(
        &json!("79e47121-02b6-4988-88a0-e61cc7a76379"),
        &json!("client-golden-1"),
        &dismissed,
    )
    .expect("real dsh cancelled body");
    assert_eq!(cancelled_body["outcome"]["kind"], "rejected");
    assert_eq!(cancelled_body["outcome"]["error"]["code"], "ASK_CANCELLED");
}

/// The real dsh approval: waterfall `approval/request` (plus its journal-event
/// `approval/asked` form) and the `allowed-once` outcome vocabulary. dsh cannot
/// express allow-always; the contract must not offer it.
#[test]
fn dsh_approval_golden_replays() {
    let frame = fixture("dsh", "0.2.2-rc.1", "approval-request.json");
    assert_eq!(frame["type"], "waterfall");
    assert_eq!(frame["event"], "approval/request");
    assert_eq!(frame["eventId"], "d6a25810-6a0b-468d-bac2-79170142a018");
    assert_eq!(frame["request"]["toolName"], "bash");
    assert_eq!(frame["request"]["callId"], "call_b5e9197e31fb44859c730818");
    // Not a question frame.
    assert!(map_question_inbound(QuestionProvider::Dsh, &frame, "s").is_none());

    let mapped = map_approval_inbound(QuestionProvider::Dsh, &frame, "golden-session")
        .expect("real dsh approval maps");
    assert_eq!(
        mapped.native.event_id.as_deref(),
        Some("d6a25810-6a0b-468d-bac2-79170142a018")
    );
    assert_eq!(
        mapped.native.call_id.as_deref(),
        Some("call_b5e9197e31fb44859c730818")
    );
    match &mapped.kind {
        pharos_api::ApprovalKind::ToolPermission {
            tool_name,
            explanation,
            ..
        } => {
            assert_eq!(tool_name, "bash");
            assert!(
                explanation
                    .as_deref()
                    .unwrap_or_default()
                    .contains("danger-full-access")
            );
        }
        other => panic!("expected real tool permission, got {other:?}"),
    }
    assert_eq!(
        mapped.available_choices.as_deref(),
        Some(&["allowedOnce".to_owned(), "rejected".to_owned()][..]),
        "dsh offers allow-once/reject only (no allow-always on the wire)"
    );

    assert_eq!(
        map_approval_outbound(QuestionProvider::Dsh, None, true, false)["outcome"],
        "allowed-once"
    );
    assert_eq!(
        map_approval_outbound(QuestionProvider::Dsh, None, false, false)["outcome"],
        "rejected"
    );
    assert_eq!(
        map_approval_outbound(QuestionProvider::Dsh, None, false, true)["outcome"],
        "cancelled"
    );
    let accepted = map_approval_outbound(QuestionProvider::Dsh, None, true, false);
    assert!(accepted.get("decision").is_none());
    let body = pharos_adapter_dsh::dsh_event_result_body(
        &json!("d6a25810-6a0b-468d-bac2-79170142a018"),
        &json!("client-golden-1"),
        &accepted,
    )
    .expect("real dsh approval result body");
    assert_eq!(body["outcome"]["value"]["outcome"], "allowed-once");

    // The journal-event shape captured one sequence earlier must map too.
    let asked = fixture("dsh", "0.2.2-rc.1", "approval-asked.json");
    assert_eq!(asked["type"], "event");
    assert_eq!(asked["event"]["type"], "approval/asked");
    let from_event = map_approval_inbound(QuestionProvider::Dsh, &asked, "golden-session")
        .expect("approval/asked event maps");
    assert_eq!(
        from_event.native.call_id.as_deref(),
        Some("call_b5e9197e31fb44859c730818")
    );

    // The outcome notification itself is not a request and must not become a card.
    let decided = fixture("dsh", "0.2.2-rc.1", "approval-decided.json");
    assert_eq!(decided["event"]["type"], "approval/decided");
    assert_eq!(decided["event"]["data"]["outcome"], "allowed-once");
    assert!(map_approval_inbound(QuestionProvider::Dsh, &decided, "s").is_none());
}

/// Todo frames have no HITL mapper yet, but the real shape is stored and
/// parse-locked so a dsh upgrade cannot silently change it without the golden
/// drift test noticing.
#[test]
fn dsh_todo_golden_is_parse_locked() {
    let frame = fixture("dsh", "0.2.2-rc.1", "todo.json");
    assert_eq!(frame["type"], "event");
    assert_eq!(frame["event"]["type"], "todo/write");
    assert!(frame["event"]["seq"].is_u64());
    assert!(frame["event"]["time"].is_u64());
    let todos = frame["event"]["data"]["todos"]
        .as_array()
        .expect("real todo/write carries todos[]");
    assert_eq!(todos.len(), 7);
    for todo in todos {
        assert!(
            todo["content"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        let status = todo["status"].as_str().expect("todo status");
        assert!(
            matches!(status, "pending" | "in_progress" | "completed"),
            "unexpected dsh todo status {status:?}"
        );
    }
    assert!(todos.iter().any(|todo| todo["status"] == "in_progress"));
    // Not a question or permission request: todo updates never surface a card.
    assert!(map_question_inbound(QuestionProvider::Dsh, &frame, "s").is_none());
    assert!(map_approval_inbound(QuestionProvider::Dsh, &frame, "s").is_none());
}

/// Goal frames (change + activation) are likewise stored and parse-locked.
#[test]
fn dsh_goal_goldens_are_parse_locked() {
    let change = fixture("dsh", "0.2.2-rc.1", "goal-change.json");
    assert_eq!(change["type"], "event");
    assert_eq!(change["event"]["type"], "goal/change");
    let data = &change["event"]["data"];
    assert_eq!(data["operation"], "create");
    assert_eq!(data["goal"]["phase"], "active");
    assert_eq!(data["goal"]["maxGoalRounds"], 256);
    assert_eq!(data["roundsStarted"], 0);
    let goal_id = data["goal"]["id"]
        .as_str()
        .expect("real goal id")
        .to_owned();
    assert!(goal_id.starts_with("goal-"));
    assert!(map_question_inbound(QuestionProvider::Dsh, &change, "s").is_none());
    assert!(map_approval_inbound(QuestionProvider::Dsh, &change, "s").is_none());

    let activation = fixture("dsh", "0.2.2-rc.1", "goal-activation.json");
    assert_eq!(activation["type"], "emit");
    assert_eq!(activation["event"], "goal/activation-changed");
    let args = activation["args"]
        .as_array()
        .expect("real emit carries args[]");
    assert_eq!(args.len(), 1);
    assert_eq!(args[0]["goal"]["id"], goal_id.as_str());
    assert_eq!(args[0]["goal"]["activation"], "armed");
    assert!(map_question_inbound(QuestionProvider::Dsh, &activation, "s").is_none());
    assert!(map_approval_inbound(QuestionProvider::Dsh, &activation, "s").is_none());
}

/// Providers without a real captured frame must say so explicitly and must not
/// carry hand-written "golden" JSON. The replay path skips them.
#[test]
fn providers_without_captures_are_explicitly_pending() {
    let pending = ["codex", "claude", "cursor-acp", "cursor", "agy", "mcp"];
    for provider in pending {
        let dir = fixtures_root().join(provider);
        let pending_file = dir.join("PENDING.md");
        let text = fs::read_to_string(&pending_file).unwrap_or_else(|error| {
            panic!(
                "{} is missing {}; every provider without a real capture must document why: {error}",
                dir.display(),
                pending_file.display()
            )
        });
        assert!(
            text.contains("PENDING"),
            "{} must be clearly marked PENDING",
            pending_file.display()
        );
        assert!(
            text.len() > 100,
            "{} must explain the missing capture, not be a stub",
            pending_file.display()
        );
        let json: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("read provider fixture dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        assert!(
            json.is_empty(),
            "{} has fixture JSON despite being marked pending; hand-written blobs are \
             unit tests, never goldens: {json:?}",
            dir.display()
        );
    }
}

/// No fixture may contain plaintext secret material, and any future secret
/// answer golden must carry the placeholder, not a value.
#[test]
fn golden_fixtures_contain_no_plaintext_secrets() {
    let forbidden = [
        "sk-",
        "sk_live",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "AKIA",
        "BEGIN RSA PRIVATE KEY",
        "BEGIN OPENSSH PRIVATE KEY",
        "password=",
    ];
    let mut checked = 0_usize;
    for json_file in json_files_under(&fixtures_root()) {
        let raw = fs::read_to_string(&json_file).expect("read fixture");
        serde_json::from_str::<Value>(&raw)
            .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", json_file.display()));
        for needle in forbidden {
            assert!(
                !raw.contains(needle),
                "{} contains a plaintext-secret-looking token {needle:?}; \
                 redact it to SECRET_ANSWER_PLACEHOLDER (•••• provided)",
                json_file.display()
            );
        }
        if raw.contains("\"isSecret\": true") || raw.contains("\"secret\": true") {
            assert!(
                raw.contains(pharos_hitl::SECRET_ANSWER_PLACEHOLDER),
                "{} has a secret question but no redacted answer placeholder",
                json_file.display()
            );
        }
        checked += 1;
    }
    assert!(
        checked >= 7,
        "expected the dsh golden fixtures to be present"
    );
}

fn json_files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension == "json")
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Every golden version dir must carry provenance so a later E2E refresh is
/// traceable (capture origin, CLI version, date/timezone).
#[test]
fn golden_manifests_carry_provenance() {
    let mut found = 0_usize;
    for provider_dir in sorted_dirs(&fixtures_root()) {
        for version_dir in sorted_dirs(&provider_dir) {
            let manifest_path = version_dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            found += 1;
            let manifest: Value =
                serde_json::from_str(&fs::read_to_string(&manifest_path).expect("read manifest"))
                    .expect("manifest JSON");
            assert_eq!(
                manifest["provider"],
                provider_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
            );
            assert!(
                manifest["cliVersion"]
                    .as_str()
                    .is_some_and(|v| !v.is_empty())
            );
            assert!(
                manifest["capturedDate"]
                    .as_str()
                    .is_some_and(|v| !v.is_empty())
            );
            assert!(
                manifest["capturedTimezone"]
                    .as_str()
                    .is_some_and(|v| v.contains('/')),
                "capture timezone must be explicit (Europe/Copenhagen)"
            );
            assert!(
                manifest["capturedFrom"]
                    .as_str()
                    .is_some_and(|v| !v.is_empty())
            );
            assert!(
                version_dir.join("SOURCE.md").is_file(),
                "{} needs a human-readable SOURCE.md",
                version_dir.display()
            );
        }
    }
    assert!(
        found >= 1,
        "expected at least the dsh 0.2.2-rc.1 golden dir"
    );
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}
