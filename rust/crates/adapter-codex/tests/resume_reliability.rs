//! Explicit live provider check. Uses only fresh owned Sessions/profile and
//! never replays retained failed requests. Run with --ignored --nocapture.
use pharos_codex_adapter::{
    CodexSessionAdapter, PromptMode, SessionAdapter, StartSessionRequest, TurnStatus,
};
use serde_json::json;
use std::{fs, path::PathBuf, time::Duration};

#[test]
#[ignore = "requires authenticated Codex and explicit live-provider execution"]
fn fresh_sessions_survive_repeated_owner_adapter_restart() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf();
    let base = root
        .join("internal/evidence/2026-11-21_agent-turn-reliability")
        .join(format!("live-resume-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&base).unwrap();
    let home = base.join("codex-home");
    let work = base.join("work");
    fs::create_dir(&work).unwrap();
    let mut records = Vec::new();
    for case in 0..3 {
        let word = format!("PHAROS_{}", uuid::Uuid::new_v4().simple());
        let request = StartSessionRequest {
            workspace_path: work.display().to_string(),
            model: Some("gpt-6.1-terra".into()),
            mode: None,
        };
        let mut adapter = CodexSessionAdapter::connect_stdio_isolated(&home).unwrap();
        let session = adapter.start_session(request.clone()).unwrap();
        let native = session.vendor_thread_id.clone();
        for round in 0..3 {
            if round > 0 {
                drop(adapter);
                adapter = CodexSessionAdapter::connect_stdio_isolated(&home).unwrap();
                let resumed = adapter.resume_session(request.clone(), &native).unwrap();
                assert_eq!(resumed.vendor_thread_id, native);
            }
            let prompt = if round == 0 {
                format!(
                    "Remember this exact word: {word}. Reply with only that word. Do not use tools."
                )
            } else {
                "Reply with only the exact word I asked you to remember earlier. Do not use tools."
                    .into()
            };
            let turn = adapter
                .send_prompt(&native, &prompt, PromptMode::Queue)
                .unwrap();
            let result = adapter.wait_turn(&native, &turn.turn_id, Duration::from_secs(90));
            records.push(json!({"case":case,"round":round,"nativeId":native,
                "turnId":turn.turn_id,"expectedWord":word,"outcome":format!("{result:?}")}));
            fs::write(
                base.join("observations.json"),
                serde_json::to_vec_pretty(&records).unwrap(),
            )
            .unwrap();
            let outcome = result.unwrap();
            assert_eq!(
                outcome.status,
                TurnStatus::Completed,
                "{}; evidence={}",
                outcome.failure_detail(),
                base.display()
            );
            assert_eq!(
                outcome.assistant_text.trim(),
                word,
                "same-native context recall; evidence={}",
                base.display()
            );
        }
    }
    fs::write(base.join("passed.json"),serde_json::to_vec_pretty(&json!({"passed":true,"cases":3,"turns":9,"restarts":6,"observations":"observations.json"})).unwrap()).unwrap();
    println!("LIVE_RESUME_EVIDENCE={}", base.display());
}
