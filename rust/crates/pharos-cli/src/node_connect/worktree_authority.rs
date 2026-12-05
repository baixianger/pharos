//! Resolve Git metadata that worktree creation will modify so policy can authorize it.
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn common_dir(repo: &Path) -> io::Result<PathBuf> {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    let result = command
        .args(["-c", hooks, "-c", "core.fsmonitor=false", "-C"])
        .arg(repo)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other("cannot resolve Git common directory"));
    }
    let output = std::str::from_utf8(&result.stdout)
        .map_err(|_| io::Error::other("invalid Git common directory"))?;
    let value = output
        .strip_suffix('\n')
        .unwrap_or(output)
        .strip_suffix('\r')
        .unwrap_or(output.strip_suffix('\n').unwrap_or(output));
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(io::Error::other("invalid Git common directory"));
    }
    let canonical = std::fs::canonicalize(path)?;
    if !canonical.is_dir() {
        return Err(io::Error::other("invalid Git common directory"));
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_policy::{Capability, CapabilityPolicy};
    fn git(repo: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git setup failed");
    }
    #[test]
    fn linked_worktree_common_directory_requires_its_own_authority() {
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("original");
        let linked = tmp.path().join("linked");
        std::fs::create_dir(&original).unwrap();
        git(&original, &["init"]);
        git(&original, &["config", "user.name", "Test"]);
        git(&original, &["config", "user.email", "test@example.test"]);
        git(&original, &["commit", "--allow-empty", "-m", "initial"]);
        git(
            &original,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        let actual = common_dir(&linked).unwrap();
        assert_eq!(
            actual,
            std::fs::canonicalize(original.join(".git")).unwrap()
        );
        let limited =
            CapabilityPolicy::new(&[linked.clone()], [Capability::SessionCreate]).unwrap();
        assert!(
            limited
                .authorize_path(Capability::SessionCreate, &linked)
                .is_ok()
        );
        assert!(
            limited
                .authorize_path(Capability::SessionCreate, &actual)
                .is_err()
        );
        let broad = CapabilityPolicy::new(&[tmp.path().to_path_buf()], [Capability::SessionCreate])
            .unwrap();
        assert!(
            broad
                .authorize_path(Capability::SessionCreate, &actual)
                .is_ok()
        );
        assert!(
            broad
                .authorize_path(Capability::SessionCreate, &linked)
                .is_ok()
        );
        let normal =
            CapabilityPolicy::new(&[original.clone()], [Capability::SessionCreate]).unwrap();
        assert!(
            normal
                .authorize_path(Capability::SessionCreate, &common_dir(&original).unwrap())
                .is_ok()
        );
    }
}
