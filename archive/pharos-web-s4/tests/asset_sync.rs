use std::path::Path;

/// Legacy root `webui/` was removed. Production static root is `apps/web/dist`
/// (after Vite build). Integration tests fall back to crate `testdata/static`.
#[test]
fn static_roots_available() {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let testdata = crate_root.join("testdata/static/index.html");
    assert!(
        testdata.is_file(),
        "pharos-web testdata/static/index.html must exist for HTTP e2e without a Vite build"
    );
    let resolved = pharos_web::resolve_webui_dir(None).expect("resolve_webui_dir");
    assert!(
        resolved.join("index.html").is_file(),
        "resolve_webui_dir must yield a directory with index.html, got {}",
        resolved.display()
    );
}
