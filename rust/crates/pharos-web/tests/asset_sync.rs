use std::path::Path;

/// Historical Swift WebCanvas mirror was removed 2026-11-29. `webui/` remains
/// the static root for `pharos-web` until migrated to `apps/web` dist
/// (`docs/cleanup/legacy-removal-2026-11-29.md`).
#[test]
fn webui_static_root_still_present() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let index = root.join("webui/index.html");
    assert!(
        index.is_file(),
        "webui/index.html must exist for pharos-web static hosting"
    );
}
