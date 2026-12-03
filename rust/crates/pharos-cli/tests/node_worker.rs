//! The standalone HTTP poller is retired; execution and receipt recovery use
//! the WebSocket worker tests in src/node_worker.rs.
use std::process::Command;

#[test]
fn legacy_http_worker_is_rejected_without_opening_state() {
    let root = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .arg("node-worker")
        .arg("--device-file")
        .arg(root.path().join("device"))
        .arg("--grant-file")
        .arg(root.path().join("grant"))
        .arg("--journal-dir")
        .arg(root.path().join("journal"))
        .arg("--once")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("HTTP command polling was removed"));
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}
