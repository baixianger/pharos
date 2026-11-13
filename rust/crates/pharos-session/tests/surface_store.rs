//! `SurfaceStore` atomic-write / retention / eviction tests (REPORT §9 Phase 1).
//!
//! The retention limits are shrunk so eviction is cheap to exercise; the production
//! defaults are the REPORT §5.6 caps and are asserted in `pharos-store-schema`.

use std::fs;

use pharos_protocol::session_surface::{
    ModelSection, SESSION_SURFACE_CONTRACT_VERSION, SessionSurface, SurfaceAdapterKind,
    SurfaceSectionKind, SurfaceSections, surface_capability_entries,
};
use pharos_session::surface_store::{
    SurfaceArtifactRecord, SurfaceStore, SurfaceStoreLimits, encode_component,
};

fn limits() -> SurfaceStoreLimits {
    SurfaceStoreLimits {
        max_artifact_bytes_per_session: 10,
        max_terminal_bytes_per_stream: 8,
        max_terminal_streams: 2,
        max_commands: 2,
        max_command_output_bytes: 8,
    }
}

fn snapshot(session_id: &str, revision: u64) -> SessionSurface {
    SessionSurface {
        schema_version: SESSION_SURFACE_CONTRACT_VERSION,
        session_id: session_id.to_string(),
        revision,
        generated_at: format!("2026-11-13T00:00:{revision:02}Z"),
        adapter_kind: "dsh".to_string(),
        capabilities: surface_capability_entries(SurfaceAdapterKind::Dsh),
        sections: SurfaceSections {
            model: Some(ModelSection {
                revision,
                updated_at: format!("2026-11-13T00:00:{revision:02}Z"),
                source: "dsh".to_string(),
                model: Some("fake-model".to_string()),
                ..ModelSection::default()
            }),
            ..SurfaceSections::default()
        },
    }
}

fn store(data_dir: &tempfile::TempDir) -> SurfaceStore {
    SurfaceStore::open_with_limits(data_dir.path(), limits()).expect("open store")
}

#[test]
fn snapshot_and_index_roundtrip() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    assert_eq!(store.root(), data_dir.path().join("surfaces"));
    assert!(store.read_snapshot("sess-1").expect("read empty").is_none());
    assert!(store.list_sessions().expect("empty index").is_empty());

    let surface = snapshot("sess-1", 3);
    store.write_snapshot(&surface).expect("write snapshot");
    assert!(store.root().join("sess-1.json").is_file());
    assert_eq!(store.read_snapshot("sess-1").expect("read"), Some(surface));

    let index = store.read_index().expect("index");
    let entry = index.sessions.get("sess-1").expect("indexed");
    assert_eq!(entry.revision, 3);
    assert_eq!(entry.adapter_kind, "dsh");
    assert_eq!(entry.updated_at, "2026-11-13T00:00:03Z");

    // A newer revision replaces the snapshot; index follows.
    let newer = snapshot("sess-1", 4);
    store.write_snapshot(&newer).expect("write newer");
    assert_eq!(
        store.read_index().expect("index").sessions["sess-1"].revision,
        4
    );

    // A stale revision is rejected (no rollback from a racing projection).
    let error = store
        .write_snapshot(&snapshot("sess-1", 2))
        .expect_err("stale write must fail");
    assert!(format!("{error}").contains("stale snapshot"));
    assert_eq!(
        store
            .read_snapshot("sess-1")
            .expect("read")
            .expect("present")
            .revision,
        4
    );
}

#[test]
fn corrupt_store_file_is_an_error_not_a_silent_reset() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    store.write_snapshot(&snapshot("sess-1", 1)).expect("write");
    fs::write(store.root().join("sess-1.json"), b"{ not json").expect("corrupt");
    let error = store
        .read_snapshot("sess-1")
        .expect_err("corrupt snapshot must error");
    assert!(format!("{error}").contains("corrupt"));

    fs::write(store.root().join("index.json"), b"").expect("empty");
    let error = store.read_index().expect_err("empty index must error");
    assert!(format!("{error}").contains("empty"));

    fs::write(
        store.root().join("index.json"),
        br#"{"version":9,"sessions":{}}"#,
    )
    .expect("wrong version");
    let error = store.read_index().expect_err("wrong version must error");
    assert!(format!("{error}").contains("unsupported version"));
}

#[test]
fn hostile_ids_cannot_escape_the_store_root() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    // Encoding keeps `..` out of a path component, so the write is confined.
    store
        .write_snapshot(&snapshot("../escape", 1))
        .expect("encoded session id is safe");
    assert!(!data_dir.path().join("escape.json").exists());
    assert!(store.read_snapshot("../escape").expect("read").is_some());
    assert!(
        store
            .append_terminal("sess-1", "../../escape", b"x", "2026-11-13T00:00:00Z")
            .is_ok()
    );
    assert!(!data_dir.path().join("escape.bin").exists());
    assert_eq!(
        encode_component("../../escape").expect("encode"),
        "%2e%2e%2f%2e%2e%2fescape"
    );
}

#[test]
fn atomic_writes_leave_no_temp_files() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    store.write_snapshot(&snapshot("sess-1", 1)).expect("write");
    store
        .put_artifact(
            "sess-1",
            SurfaceArtifactRecord::new("art-1", "/fake/a.txt", "modified"),
            b"abc",
            Some("diff --fake\n"),
        )
        .expect("artifact");
    store
        .append_terminal("sess-1", "term-1", b"hello", "2026-11-13T00:00:00Z")
        .expect("terminal");
    store
        .append_command_output("sess-1", "cmd-1", b"hello", "2026-11-13T00:00:00Z")
        .expect("command");

    let mut temp_files = Vec::new();
    walk(&data_dir.path().join("surfaces"), &mut temp_files);
    assert!(
        temp_files.is_empty(),
        "atomic writes must not leave temp files: {temp_files:?}"
    );
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(".tmp."))
        {
            out.push(path);
        }
    }
}

#[test]
fn artifact_blobs_are_deduped_by_sha256() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    let stored = store
        .put_artifact(
            "sess-1",
            SurfaceArtifactRecord::new("art-1", "/fake/a.txt", "modified"),
            b"abc",
            Some("diff --fake\n"),
        )
        .expect("artifact");
    // sha256("abc")
    assert_eq!(
        stored.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(!stored.truncated);
    assert!(
        store
            .root()
            .join("sess-1/blobs")
            .join(&stored.sha256)
            .is_file()
    );

    // Same bytes for a different artifact → one blob file (content addressed).
    store
        .put_artifact(
            "sess-1",
            SurfaceArtifactRecord::new("art-2", "/fake/b.txt", "added"),
            b"abc",
            None,
        )
        .expect("artifact 2");
    let blobs = fs::read_dir(store.root().join("sess-1/blobs"))
        .expect("blobs dir")
        .count();
    assert_eq!(blobs, 1);

    assert_eq!(
        store
            .read_blob("sess-1", &stored.sha256)
            .expect("read blob"),
        Some(b"abc".to_vec())
    );
    assert!(store.read_blob("sess-1", "../nope").is_err());
    assert!(
        store
            .read_blob("sess-1", &"0".repeat(64))
            .expect("missing blob")
            .is_none()
    );
}

#[test]
fn artifact_cap_evicts_oldest_and_reports_truncated() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir); // cap 10 bytes
    let mut evicted = Vec::new();
    let mut truncated = false;
    for index in 0..4 {
        let content = format!("{index:04}");
        let stored = store
            .put_artifact(
                "sess-1",
                SurfaceArtifactRecord::new(
                    format!("art-{index}"),
                    format!("/fake/{index}.txt"),
                    "modified",
                ),
                content.as_bytes(),
                None,
            )
            .expect("artifact");
        evicted.extend(stored.evicted);
        truncated |= stored.truncated;
    }
    // 4 x 4 bytes > 10 → the oldest two are evicted, truncated is visible.
    assert_eq!(evicted, vec!["art-0".to_string(), "art-1".to_string()]);
    assert!(truncated);
    let manifest = store.artifact_manifest("sess-1").expect("manifest");
    assert!(manifest.truncated);
    assert_eq!(manifest.total_bytes, 8);
    assert_eq!(manifest.items.len(), 4, "evicted records stay visible");
    assert!(manifest.items[0].evicted);
    assert!(manifest.items[1].evicted);
    assert!(!manifest.items[2].evicted);
    assert!(!manifest.items[3].evicted);
}

#[test]
fn oversized_artifact_is_marked_not_silently_stored() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir); // cap 10 bytes
    let stored = store
        .put_artifact(
            "sess-1",
            SurfaceArtifactRecord::new("art-big", "/fake/big.bin", "added"),
            b"0123456789abcdef",
            None,
        )
        .expect("artifact");
    assert!(stored.truncated);
    assert_eq!(stored.bytes, 16);
    let manifest = store.artifact_manifest("sess-1").expect("manifest");
    assert_eq!(manifest.total_bytes, 0);
    assert!(manifest.items[0].oversized);
    assert!(manifest.items[0].evicted);
    assert!(
        !store.root().join("sess-1/blobs").exists()
            || fs::read_dir(store.root().join("sess-1/blobs"))
                .expect("blobs")
                .count()
                == 0
    );
}

#[test]
fn artifact_diff_roundtrips() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    store
        .put_artifact(
            "sess-1",
            SurfaceArtifactRecord::new("art-1", "/fake/a.txt", "modified"),
            b"hello\n",
            Some("diff --git a/a.txt b/a.txt\n"),
        )
        .expect("artifact");
    assert_eq!(
        store.read_diff("sess-1", "art-1").expect("diff").as_deref(),
        Some("diff --git a/a.txt b/a.txt\n")
    );
    assert!(
        store
            .read_diff("sess-1", "missing")
            .expect("none")
            .is_none()
    );
}

#[test]
fn terminal_ring_buffer_caps_window_and_reports_truncated() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir); // 8 bytes per stream
    let first = store
        .append_terminal("sess-1", "term-1", b"abcdef", "2026-11-13T00:00:00Z")
        .expect("append");
    assert_eq!(first.retained_bytes, 6);
    assert!(!first.truncated);
    let second = store
        .append_terminal("sess-1", "term-1", b"ghij", "2026-11-13T00:00:01Z")
        .expect("append");
    assert_eq!(second.total_bytes, 10);
    assert_eq!(second.retained_bytes, 8);
    assert_eq!(second.window_start, 2);
    assert!(second.truncated);
    let stream = store
        .read_terminal("sess-1", "term-1")
        .expect("read")
        .expect("stream");
    assert_eq!(stream.bytes, b"cdefghij");
    assert_eq!(stream.window_start, 2);
    assert_eq!(stream.total_bytes, 10);
    assert!(stream.truncated);
    assert!(
        store
            .read_terminal("sess-1", "missing")
            .expect("none")
            .is_none()
    );
}

#[test]
fn terminal_stream_count_cap_evicts_oldest() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir); // at most 2 streams
    for index in 0..3 {
        store
            .append_terminal(
                "sess-1",
                &format!("term-{index}"),
                b"x",
                "2026-11-13T00:00:00Z",
            )
            .expect("append");
    }
    let third = store
        .append_terminal("sess-1", "term-1", b"y", "2026-11-13T00:00:01Z")
        .expect("append");
    assert!(
        store
            .read_terminal("sess-1", "term-0")
            .expect("none")
            .is_none()
    );
    assert!(
        store
            .read_terminal("sess-1", "term-1")
            .expect("present")
            .is_some()
    );
    assert!(
        store
            .read_terminal("sess-1", "term-2")
            .expect("present")
            .is_some()
    );
    // `term-1` was refreshed, so it is retained; only the oldest stream was evicted.
    assert!(third.evicted_streams.is_empty() || third.evicted_streams[0] == "term-0");
}

#[test]
fn command_output_caps_and_count_evicts_oldest() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir); // 8 bytes retained, at most 2 commands
    let first = store
        .append_command_output("sess-1", "cmd-1", b"abcdef", "2026-11-13T00:00:00Z")
        .expect("command");
    assert_eq!(first.retained_bytes, 6);
    assert!(!first.truncated);
    let second = store
        .append_command_output("sess-1", "cmd-1", b"ghijkl", "2026-11-13T00:00:01Z")
        .expect("command");
    assert_eq!(second.total_bytes, 12);
    assert_eq!(second.retained_bytes, 8);
    assert!(second.truncated);
    let output = store
        .read_command_output("sess-1", "cmd-1")
        .expect("read")
        .expect("output");
    assert_eq!(output.bytes, b"abcdefgh");
    assert!(output.truncated);

    store
        .append_command_output("sess-1", "cmd-2", b"22", "2026-11-13T00:00:02Z")
        .expect("command 2");
    let third = store
        .append_command_output("sess-1", "cmd-3", b"33", "2026-11-13T00:00:03Z")
        .expect("command 3");
    assert_eq!(third.evicted_commands, vec!["cmd-1".to_string()]);
    assert!(
        store
            .read_command_output("sess-1", "cmd-1")
            .expect("none")
            .is_none()
    );
    assert!(
        store
            .read_command_output("sess-1", "cmd-3")
            .expect("present")
            .is_some()
    );
    assert!(!store.root().join("sess-1/commands/cmd-1.log").exists());
}

#[test]
fn stored_snapshot_sections_are_capability_honest() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let store = store(&data_dir);
    let surface = snapshot("sess-1", 1);
    store.write_snapshot(&surface).expect("write");
    let read = store
        .read_snapshot("sess-1")
        .expect("read")
        .expect("present");
    assert!(read.satisfies_capability_honesty());
    assert_eq!(
        read.sections.kinds(),
        vec![SurfaceSectionKind::Model],
        "only stored sections are visible"
    );
    assert!(read.sections.todos.is_none());
}
