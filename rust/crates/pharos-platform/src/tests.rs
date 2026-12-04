use super::*;
use std::{
    fs,
    io::{Read, Write},
};

#[test]
fn new_private_directory_refuses_existing_paths_without_modifying_them() {
    let scratch = tempfile::tempdir().unwrap();
    let parent = scratch.path().join("private");
    create_private_dir(&parent).unwrap();
    let directory = parent.join("export");
    create_new_private_dir(&directory).unwrap();
    verify_private_dir(&directory).unwrap();
    let marker = directory.join("marker");
    fs::write(&marker, b"preserve").unwrap();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(&directory).unwrap().permissions().mode()
    };
    assert_eq!(
        create_new_private_dir(&directory).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&marker).unwrap(), b"preserve");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&directory).unwrap().permissions().mode(), mode);
    }
    verify_private_dir(&directory).unwrap();
    assert!(create_new_private_dir(&parent.join("missing").join("child")).is_err());
    assert!(!parent.join("missing").exists());
}

#[test]
fn private_state_preserves_content_and_refuses_overwrite_or_hard_links() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("private state 测试");
    create_private_dir(&root).unwrap();
    verify_private_dir(&root).unwrap();
    let path = root.join("token");
    let mut created = create_private_file(&path).unwrap();
    created.write_all(b"synthetic-state").unwrap();
    created.sync_all().unwrap();
    drop(created);
    let mut bytes = String::new();
    open_private_file(&path)
        .unwrap()
        .read_to_string(&mut bytes)
        .unwrap();
    assert_eq!(bytes, "synthetic-state");
    assert!(create_private_file(&path).is_err());
    fs::hard_link(&path, root.join("alias")).unwrap();
    assert_eq!(
        open_private_file(&path).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    fs::remove_file(root.join("alias")).unwrap();
    assert!(open_private_file(&path).is_ok());
}

#[test]
fn broad_file_access_is_rejected_without_changing_content_or_permissions() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("state");
    create_private_dir(&root).unwrap();
    let path = root.join("token");
    drop(create_private_file(&path).unwrap());
    fs::write(&path, b"synthetic-state").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        // Native OS tooling grants Everyone read access to a task-owned file.
        // Numeric SID works independently of the runner's display language.
        let output = std::process::Command::new("icacls.exe")
            .arg(&path)
            .args(["/grant", "*S-1-1-0:(R)"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        open_private_file(&path).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(&path).unwrap(), b"synthetic-state");
    // A second attempt still rejects it: validation must not silently chmod/re-ACL.
    assert!(open_private_file(&path).is_err());
}

#[cfg(unix)]
#[test]
fn final_file_and_directory_symlinks_are_rejected() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("state");
    create_private_dir(&root).unwrap();
    let target = root.join("token");
    drop(create_private_file(&target).unwrap());
    std::os::unix::fs::symlink(&target, root.join("linked-token")).unwrap();
    assert!(open_private_file(&root.join("linked-token")).is_err());
    let alias = scratch.path().join("linked-dir");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    assert!(verify_private_dir(&alias).is_err());
    assert!(create_private_dir(&alias).is_err());
    assert!(create_new_private_dir(&alias).is_err());
    assert!(fs::symlink_metadata(&alias)
        .unwrap()
        .file_type()
        .is_symlink());
    verify_private_dir(&root).unwrap();
}

#[cfg(windows)]
#[test]
fn directory_junction_and_device_names_are_rejected() {
    use std::os::windows::fs::MetadataExt;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("state");
    create_private_dir(&root).unwrap();
    let alias = scratch.path().join("junction");
    let output = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&alias)
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(verify_private_dir(&alias).is_err());
    assert!(create_private_dir(&alias).is_err());
    assert!(create_new_private_dir(&alias).is_err());
    assert_ne!(
        fs::symlink_metadata(&alias).unwrap().file_attributes() & 0x400,
        0
    );
    verify_private_dir(&root).unwrap();
    assert!(open_private_file(Path::new(r"\\.\pipe\not-a-state-file")).is_err());
    assert!(create_private_file(&root.join("token:stream")).is_err());
    for name in [
        "NUL",
        "nul.txt",
        "CON",
        "CONIN$",
        "COM1",
        "COM¹.log",
        "LPT9",
        "LPT².log",
    ] {
        assert_eq!(
            create_private_file(&root.join(name)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{name}"
        );
        assert_eq!(
            open_private_file(&root.join(name)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{name}"
        );
    }
}

#[test]
fn atomic_replacement_keeps_open_reader_on_its_original_contents() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("state");
    create_private_dir(&root).unwrap();
    let target = root.join("state.json");
    let replacement = root.join("replacement");
    let mut file = create_private_file(&target).unwrap();
    file.write_all(b"old").unwrap();
    drop(file);
    let mut reader = open_private_file(&target).unwrap();
    let mut file = create_private_file(&replacement).unwrap();
    file.write_all(b"new").unwrap();
    drop(file);
    fs::rename(&replacement, &target).unwrap();
    let mut old = String::new();
    reader.read_to_string(&mut old).unwrap();
    assert_eq!(old, "old");
    let mut new = String::new();
    open_private_file(&target)
        .unwrap()
        .read_to_string(&mut new)
        .unwrap();
    assert_eq!(new, "new");
}
