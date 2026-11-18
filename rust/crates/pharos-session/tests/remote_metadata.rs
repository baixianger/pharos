use pharos_api::SessionSummary;
use pharos_session::remote::{session_summary_from_wire, session_summary_to_wire};

#[test]
fn owning_host_inventory_preserves_discovered_identity_and_resume_metadata() {
    let session: SessionSummary = serde_json::from_value(serde_json::json!({
        "sessionId":"discovered-cursor-1","machineId":"owner-b","agentType":"cursor-acp",
        "workspacePath":"/owned/project","title":"Session","status":"idle",
        "updatedAt":"2026-11-18T10:00:00Z","avatarSeed":"s1",
        "provenance":"discovered","nativeId":"native-1","resumeCommand":"agent --resume native-1"
    }))
    .unwrap();
    let returned = session_summary_from_wire("owner-b", session_summary_to_wire(&session));
    assert_eq!(returned.provenance, session.provenance);
    assert_eq!(returned.native_id, session.native_id);
    assert_eq!(returned.resume_command, session.resume_command);
    assert_eq!(returned.session_id, "peer:owner-b:discovered-cursor-1");
    assert_eq!(returned.machine_id, "owner-b");
}
