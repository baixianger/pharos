use std::path::PathBuf;
use std::process::Command;

    #[test]
    fn finds_user_installation_when_finder_path_omits_local_bin() {
        const PROBE: &str = "PHAROS_TEST_CLAUDE_HOME";
        if let Some(home) = std::env::var_os(PROBE) {
            assert_eq!(
                crate::services::resolve_claude_executable().unwrap(),
                PathBuf::from(home).join(".local/bin/claude")
            );
            let agents = crate::hosts::HostRegistry::with_local_host()
                .host_agents("local", true)
                .unwrap();
            assert!(
                agents
                    .iter()
                    .any(|agent| agent.provider == "claude" && agent.installed),
                "the session picker must discover the same Claude executable as the adapter"
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join(".local/bin");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("claude"), b"test fixture").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "services::claude_discovery_test::finds_user_installation_when_finder_path_omits_local_bin", "--nocapture"])
            .env("HOME", root.path())
            .env("PATH", "/usr/bin:/bin")
            .env(PROBE, root.path())
            .env_remove("PHAROS_CLAUDE_BIN")
            .output().unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "resolver child did not execute the test");
        assert!(
            output.status.success(),
            "resolver probe failed: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

