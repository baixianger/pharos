use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every regular file under `dir`, keyed by its `/`-separated path relative to
/// `dir`, mapped to its bytes. Recursive so the web UI's `vendor/dsh/`,
/// `plugins/` and `assets/` subdirectories are covered as well; the asset
/// duality invariant is byte-for-byte on the whole tree, not just top level.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    walk(dir, Path::new(""), &mut out);
    out
}

fn walk(root: &Path, relative: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    let mut entries: Vec<_> = std::fs::read_dir(root.join(relative))
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path: PathBuf = relative.join(entry.file_name());
        let file_type = entry.file_type().unwrap();
        if file_type.is_dir() {
            walk(root, &path, out);
        } else if file_type.is_file() {
            let key = path.to_string_lossy().replace('\\', "/");
            out.insert(key, std::fs::read(entry.path()).unwrap());
        } else {
            panic!("unexpected non-file entry {}", entry.path().display());
        }
    }
}

#[test]
fn app_and_web_assets_are_identical() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let webui = files(&root.join("webui"));
    let webcanvas = files(&root.join("Sources/Pharos/Resources/WebCanvas"));
    assert!(
        !webui.is_empty(),
        "webui/ must contain at least the built web assets"
    );
    assert_eq!(webcanvas, webui);
}
