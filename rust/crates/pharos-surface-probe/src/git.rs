//! Host-derived git probe (REPORT §8): `git status --porcelain=v2 --branch` in the
//! session cwd.
//!
//! The probe never fabricates a `GitSection`: it returns `None` unless the cwd is a
//! real git checkout and the `git` binary exits successfully. Output is marked
//! `derived_from: Some("git status in <root>")` so the UI can badge it as
//! host-derived rather than vendor-reported.

use pharos_protocol::session_surface::GitSection;
use std::path::Path;
use std::process::Command;

/// Whether a working `git` binary is available on this host.
///
/// Used by the crate's own live tests and available to adapters that prefer not to
/// spawn a probe on hosts without git.
pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Run the probe for `root`.
///
/// `None` when `root` is not a git checkout (`.git` missing) or when the binary is
/// missing/fails; callers then leave the git section absent (never a fake one).
pub fn git_section(root: &Path) -> Option<GitSection> {
    if !root.is_dir() || !root.join(".git").exists() {
        return None;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v2", "--branch"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(parse_git_status_v2(&stdout, root))
}

/// Parse `git status --porcelain=v2 --branch` output into a normalized section.
///
/// Porcelain v2 lines (git 2.11+):
/// - `# branch.oid|head|upstream|ab <...>` headers,
/// - `1 <XY> ...`, `2 <XY> ...` (renames), `u <XY> ...` for tracked entries,
/// - `? <path>` untracked, `! <path>` ignored.
///
/// Counts are honest: `changed` counts tracked entries only, `staged` counts tracked
/// entries whose index status is not `.`, and `untracked` counts `?` entries.
pub fn parse_git_status_v2(stdout: &str, root: &Path) -> GitSection {
    let mut branch: Option<String> = None;
    let mut upstream: Option<String> = None;
    let mut ahead: Option<u32> = None;
    let mut behind: Option<u32> = None;
    let mut changed: u32 = 0;
    let mut staged: u32 = 0;
    let mut untracked: u32 = 0;

    for line in stdout.lines() {
        if let Some(value) = line.strip_prefix("# branch.head ") {
            let value = value.trim();
            // `(detached)` is not a branch name; leave `branch` absent instead.
            if !value.is_empty() && !value.starts_with('(') {
                branch = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("# branch.upstream ") {
            let value = value.trim();
            if !value.is_empty() {
                upstream = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("# branch.ab ") {
            for token in value.split_whitespace() {
                if let Some(count) = token.strip_prefix('+') {
                    ahead = count.parse::<u32>().ok();
                } else if let Some(count) = token.strip_prefix('-') {
                    behind = count.parse::<u32>().ok();
                }
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            changed = changed.saturating_add(1);
            let index_status = line
                .split_whitespace()
                .nth(1)
                .and_then(|xy| xy.as_bytes().first().copied());
            if index_status.is_some_and(|status| status != b'.') {
                staged = staged.saturating_add(1);
            }
        } else if line.starts_with("? ") {
            untracked = untracked.saturating_add(1);
        }
    }

    let root_string = root.to_string_lossy().into_owned();
    let status_porcelain = stdout.trim_end();
    GitSection {
        is_repo: true,
        worktree: Some(root_string.clone()),
        branch,
        upstream,
        ahead,
        behind,
        status_porcelain: if status_porcelain.is_empty() {
            None
        } else {
            Some(status_porcelain.to_owned())
        },
        changed,
        staged,
        untracked,
        derived_from: Some(format!("git status in {root_string}")),
        ..GitSection::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!(
            "pharos-surface-probe-{prefix}-{}-{nanos}",
            std::process::id()
        ))
    }

    const PORCELAIN_V2: &str = "# branch.oid 3370a6ed08504a07b14c99d92e4afd84176c135e\n# branch.head master\n# branch.upstream origin/master\n# branch.ab +2 -1\n1 .M N... 100644 100644 100644 1111111111111111111111111111111111111111 1111111111111111111111111111111111111111 src/lib.rs\n1 M. N... 100644 100644 100644 2222222222222222222222222222222222222222 2222222222222222222222222222222222222222 src/main.rs\n2 R. N... 100644 100644 100644 3333333333333333333333333333333333333333 3333333333333333333333333333333333333333 R100 new_name.rs\told_name.rs\n? notes.md\n! target/\n";

    #[test]
    fn parses_porcelain_v2_headers_and_counts() {
        let section = parse_git_status_v2(PORCELAIN_V2, Path::new("/repo"));
        assert!(section.is_repo);
        assert_eq!(section.branch.as_deref(), Some("master"));
        assert_eq!(section.upstream.as_deref(), Some("origin/master"));
        assert_eq!(section.ahead, Some(2));
        assert_eq!(section.behind, Some(1));
        assert_eq!(section.changed, 3);
        assert_eq!(section.staged, 2);
        assert_eq!(section.untracked, 1);
        assert_eq!(
            section.derived_from.as_deref(),
            Some("git status in /repo")
        );
        assert_eq!(section.worktree.as_deref(), Some("/repo"));
        assert!(
            section
                .status_porcelain
                .as_deref()
                .unwrap_or_default()
                .contains("branch.head master")
        );
    }

    #[test]
    fn detached_head_has_no_branch() {
        let section = parse_git_status_v2("# branch.head (detached)\n", Path::new("/repo"));
        assert_eq!(section.branch, None);
        assert_eq!(section.changed, 0);
        assert_eq!(section.staged, 0);
    }

    #[test]
    fn malformed_lines_do_not_panic() {
        let section = parse_git_status_v2(
            "\u{0}not porcelain\n1\n2\n? \n# branch.ab + -x\n",
            Path::new("/repo"),
        );
        assert!(section.is_repo);
        assert_eq!(section.ahead, None);
        assert_eq!(section.behind, None);
    }

    #[test]
    fn missing_git_dir_is_not_a_repo() {
        let dir = scratch_dir("not-repo");
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        assert!(git_section(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_probe_on_temp_repo_when_git_is_available() {
        if !git_available() {
            // Honest skip on hosts without git; the parser tests above still run.
            return;
        }
        let dir = scratch_dir("repo");
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let initialized = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .arg("init")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !initialized {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        if fs::write(dir.join("notes.md"), "hello\n").is_err() {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        let section = git_section(&dir).expect("fresh git checkout probes");
        assert!(section.is_repo);
        assert_eq!(section.untracked, 1);
        assert_eq!(section.changed, 0);
        let expected = format!("git status in {}", dir.to_string_lossy());
        assert_eq!(section.derived_from.as_deref(), Some(expected.as_str()));
        let _ = fs::remove_dir_all(&dir);
    }
}
