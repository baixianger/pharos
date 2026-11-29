use std::process::Command;

#[test]
fn help_reports_the_built_serve_capability_without_creating_data() {
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .arg("--help")
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stderr).unwrap();
    #[cfg(feature = "daemon")]
    {
        let serve = help.lines().find(|line| line.contains("pharos serve [")).expect("daemon serve help");
        assert!(serve.contains("--role"));
        assert!(serve.contains("--addr"));
        assert!(!help.contains("serve: unavailable in this client-only build"));
    }
    #[cfg(not(feature = "daemon"))]
    assert!(help.contains("pharos serve: unavailable in this client-only build"));
    assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
}

#[cfg(not(feature = "daemon"))]
#[test]
fn client_only_serve_fails_with_actionable_message() {
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .args(["serve", "--help"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        "pharos serve is unavailable in this client-only build; use a daemon-enabled build"
    );
}
