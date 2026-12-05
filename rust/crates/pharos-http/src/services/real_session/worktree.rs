//! Explicit Git worktree creation for a new session.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use pharos_api::PharosApiError;

fn invalid(message: impl Into<String>) -> PharosApiError {
    PharosApiError::InvalidRequest {
        message: message.into(),
    }
}

fn git_command(repo: &Path, args: &[&str], mut command: Command) -> Command {
    // Do not let inherited Git settings redirect the repository, index, config,
    // or object store. Apply this after any caller-supplied environment.
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(key);
    }
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    command
        .arg("-c")
        .arg(hooks)
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(repo)
        .args(args);
    command
}

fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output, PharosApiError> {
    git_command(repo, args, Command::new("git"))
        .output()
        .map_err(|e| PharosApiError::OperationFailed {
            message: format!("could not run git: {e}"),
        })
}

fn check_checkout_filters(repo: &Path, commit: &str) -> Result<(), PharosApiError> {
    let unavailable = || invalid("cannot safely inspect checkout filters");
    let configured = git(
        repo,
        &["config", "--get-regexp", r"^filter\..*\.(smudge|process)$"],
    )?;
    if configured.status.code() == Some(1) {
        return Ok(());
    }
    if !configured.status.success() {
        return Err(unavailable());
    }
    let paths = git(repo, &["ls-tree", "-r", "--name-only", "-z", commit])?;
    if !paths.status.success() {
        return Err(unavailable());
    }
    let source = format!("--source={commit}");
    let mut child = git_command(
        repo,
        &["check-attr", &source, "--stdin", "-z", "filter"],
        Command::new("git"),
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|_| unavailable())?;
    let mut stdin = child.stdin.take().ok_or_else(unavailable)?;
    let writer = std::thread::spawn(move || stdin.write_all(&paths.stdout));
    let output = child.wait_with_output().map_err(|_| unavailable())?;
    if writer.join().ok().and_then(Result::ok).is_none() || !output.status.success() {
        return Err(unavailable());
    }
    let fields: Vec<&[u8]> = output.stdout.split(|b| *b == 0).collect();
    if fields.last() != Some(&&[][..]) || (fields.len() - 1) % 3 != 0 {
        return Err(unavailable());
    }
    for record in fields[..fields.len() - 1].chunks_exact(3) {
        let name = std::str::from_utf8(record[2]).map_err(|_| unavailable())?;
        if matches!(name, "unspecified" | "unset" | "set") {
            continue;
        }
        for kind in ["smudge", "process"] {
            let key = format!("filter.{name}.{kind}");
            let value = git(repo, &["config", "--get", &key])?;
            if value.status.success() && !value.stdout.iter().all(u8::is_ascii_whitespace) {
                return Err(invalid("checkout requires an external Git filter"));
            }
            if !value.status.success() && value.status.code() != Some(1) {
                return Err(unavailable());
            }
        }
    }
    Ok(())
}

pub(super) fn create(
    repo: &str,
    path: &str,
    base: Option<&str>,
    branch: Option<&str>,
) -> Result<(), PharosApiError> {
    let repo = Path::new(repo);
    let target = Path::new(path);
    if !repo.is_absolute()
        || !repo.is_dir()
        || !target.is_absolute()
        || target.exists()
        || target.symlink_metadata().is_ok()
        || !target.parent().is_some_and(Path::is_dir)
    {
        return Err(invalid(
            "worktree requires an existing absolute repository and a new absolute destination with an existing parent",
        ));
    }
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    let root = String::from_utf8(root.stdout).map_err(|_| invalid("invalid repository root"))?;
    if !std::fs::canonicalize(repo)
        .ok()
        .zip(std::fs::canonicalize(root.trim()).ok())
        .is_some_and(|(requested, actual)| requested == actual)
    {
        return Err(invalid("repository must be a Git worktree root"));
    }
    let base = base.unwrap_or("HEAD");
    if base.is_empty() || base.starts_with('-') || base.chars().any(char::is_control) {
        return Err(invalid("invalid worktree base"));
    }
    let check = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    if !check.status.success() {
        return Err(invalid("worktree base does not resolve to a commit"));
    }
    let commit = String::from_utf8(check.stdout).map_err(|_| invalid("invalid git commit"))?;
    let commit = commit.trim();
    check_checkout_filters(repo, commit)?;
    if let Some(branch) = branch {
        if branch.starts_with('-')
            || !git(repo, &["check-ref-format", &format!("refs/heads/{branch}")])?
                .status
                .success()
        {
            return Err(invalid("invalid worktree branch"));
        }
    }
    let mut args = vec!["worktree", "add"];
    if let Some(branch) = branch {
        args.extend(["-b", branch]);
    } else {
        args.push("--detach");
    }
    args.extend(["--", path, commit]);
    let output = git(repo, &args)?;
    if !output.status.success() {
        return Err(PharosApiError::OperationFailed {
            message: format!("git worktree creation failed for {path}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(repo: &Path, args: &[&str]) {
        let output = git(repo, args).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn creates_independent_worktree_and_rejects_unsafe_requests() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        command(&repo, &["init"]);
        command(&repo, &["config", "user.name", "Test"]);
        command(&repo, &["config", "user.email", "test@example.test"]);
        std::fs::write(repo.join("file"), "original").unwrap();
        command(&repo, &["add", "file"]);
        command(&repo, &["commit", "-m", "initial"]);
        let nested = repo.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let nested_target = temp.path().join("nested-target");
        assert!(
            create(
                nested.to_str().unwrap(),
                nested_target.to_str().unwrap(),
                None,
                None
            )
            .is_err()
        );

        // Model a hostile inherited redirect without mutating process-global env.
        let other = temp.path().join("other-repo");
        std::fs::create_dir(&other).unwrap();
        command(&other, &["init"]);
        let mut redirected = Command::new("git");
        redirected.env("GIT_DIR", other.join(".git"));
        redirected.env("GIT_WORK_TREE", &other);
        let actual = git_command(&repo, &["rev-parse", "--show-toplevel"], redirected)
            .output()
            .unwrap();
        assert!(actual.status.success());
        assert_eq!(
            std::fs::canonicalize(String::from_utf8(actual.stdout).unwrap().trim()).unwrap(),
            std::fs::canonicalize(&repo).unwrap()
        );

        #[cfg(unix)]
        let hook_marker = {
            use std::os::unix::fs::PermissionsExt;
            let marker = temp.path().join("hook-ran");
            let hook = repo.join(".git/hooks/post-checkout");
            std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            marker
        };
        let target = temp.path().join("new-worktree");
        create(
            repo.to_str().unwrap(),
            target.to_str().unwrap(),
            None,
            Some("feature-test"),
        )
        .unwrap();
        #[cfg(unix)]
        assert!(!hook_marker.exists());
        std::fs::write(target.join("file"), "changed").unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("file")).unwrap(),
            "original"
        );
        let head = git(&target, &["branch", "--show-current"]).unwrap();
        assert_eq!(
            String::from_utf8(head.stdout).unwrap().trim(),
            "feature-test"
        );
        assert!(
            create(
                repo.to_str().unwrap(),
                target.to_str().unwrap(),
                None,
                Some("other")
            )
            .is_err()
        );
        let invalid = temp.path().join("invalid");
        assert!(
            create(
                repo.to_str().unwrap(),
                invalid.to_str().unwrap(),
                None,
                Some("-bad")
            )
            .is_err()
        );
        assert!(!invalid.exists());
        #[cfg(unix)]
        {
            let marker = temp.path().join("filter-ran");
            std::fs::write(repo.join(".gitattributes"), "file filter=unsafe\n").unwrap();
            command(&repo, &["add", ".gitattributes"]);
            command(&repo, &["commit", "-m", "filtered"]);
            command(
                &repo,
                &[
                    "config",
                    "filter.unsafe.smudge",
                    &format!("touch '{}'; cat", marker.display()),
                ],
            );
            let filtered = temp.path().join("filtered");
            let error = create(
                repo.to_str().unwrap(),
                filtered.to_str().unwrap(),
                None,
                None,
            )
            .unwrap_err();
            assert!(
                matches!(error, PharosApiError::InvalidRequest { message } if message == "checkout requires an external Git filter")
            );
            assert!(!marker.exists());
            assert!(!filtered.exists());
        }
        assert!(
            create(
                repo.to_str().unwrap(),
                invalid.to_str().unwrap(),
                None,
                Some("feature-test")
            )
            .is_err()
        );
        assert!(!invalid.exists());
        assert!(
            create(
                repo.to_str().unwrap(),
                invalid.to_str().unwrap(),
                Some("missing-ref"),
                None
            )
            .is_err()
        );
        assert!(!invalid.exists());
    }
}
