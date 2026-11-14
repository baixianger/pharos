//! Session-scoped Worktree Git / PR / Cleanup routes (`G6`).
//!
//! Exposes real git status, commit, push, PR (`gh` or remote compare URL
//! fallback), and safe linked-worktree removal for any local or discovered
//! session workspace.

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use pharos_api::PharosApiError;
use pharos_session::is_remote_session_id;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGitStatusResponse {
    pub workspace_path: String,
    pub is_git_repo: bool,
    pub is_linked_worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_repository_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged_count: u32,
    pub modified_count: u32,
    pub untracked_count: u32,
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    pub gh_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitRequest {
    pub message: String,
    #[serde(default = "default_true")]
    pub stage_all: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushRequest {
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default = "default_true")]
    pub set_upstream: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPrRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteWorktreeParams {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub delete_branch: bool,
}

async fn resolve_session_workspace(
    state: &AppState,
    session_id: &str,
) -> Result<PathBuf, ApiError> {
    if is_remote_session_id(session_id) {
        return Err(ApiError::WebDetailed {
            status: StatusCode::BAD_GATEWAY,
            code: "unsupportedOperation",
            message: "worktree git operations are supported for local sessions only".into(),
            details: Value::Null,
        });
    }

    let workspace = match state.sessions.get_session(session_id).await {
        Ok(summary) => Some(summary.workspace_path),
        Err(PharosApiError::SessionNotFound { .. }) => {
            let lifecycle = state.hosts.lifecycle();
            if let Ok(Some(meta)) = lifecycle.get_session_metadata(session_id) {
                Some(meta.workspace_path)
            } else if let Ok(discovered) = lifecycle.list_discovered_sessions(None) {
                discovered
                    .into_iter()
                    .find(|rec| {
                        rec.native_id == session_id
                            || format!(
                                "discovered:{}:{}:{}",
                                rec.agent, rec.machine_id, rec.native_id
                            ) == session_id
                    })
                    .map(|rec| rec.cwd)
            } else {
                None
            }
        }
        Err(other) => return Err(other.into()),
    };

    let Some(raw_path) = workspace else {
        return Err(PharosApiError::SessionNotFound {
            id: session_id.to_owned(),
        }
        .into());
    };
    let path = PathBuf::from(raw_path.trim());
    if raw_path.trim().is_empty() || !path.is_dir() {
        return Err(ApiError::WebDetailed {
            status: StatusCode::BAD_REQUEST,
            code: "directoryUnreadable",
            message: format!("session workspace does not exist: {}", path.display()),
            details: Value::Null,
        });
    }
    Ok(path)
}

pub async fn get_session_git_status(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let workspace = resolve_session_workspace(&state, &session_id).await?;
    let status = tokio::task::spawn_blocking(move || inspect_git_status(&workspace))
        .await
        .map_err(|error| ApiError::WebDetailed {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "gitWorkerFailed",
            message: error.to_string(),
            details: Value::Null,
        })??;
    Ok(Json(json!(status)))
}

pub async fn commit_session_git(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    Json(body): Json<GitCommitRequest>,
) -> ApiResult<Json<Value>> {
    let message = body.message.trim().to_owned();
    if message.is_empty() {
        return Err(ApiError::invalid_request("commit message is required"));
    }
    let stage_all = body.stage_all;
    let workspace = resolve_session_workspace(&state, &session_id).await?;
    let result =
        tokio::task::spawn_blocking(move || commit_workspace(&workspace, &message, stage_all))
            .await
            .map_err(|error| ApiError::WebDetailed {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                code: "gitWorkerFailed",
                message: error.to_string(),
                details: Value::Null,
            })??;
    Ok(Json(result))
}

pub async fn push_session_git(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    body: Option<Json<GitPushRequest>>,
) -> ApiResult<Json<Value>> {
    let req = body.map(|Json(inner)| inner).unwrap_or_default();
    let remote = req
        .remote
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("origin")
        .to_owned();
    if remote.starts_with('-') {
        return Err(ApiError::invalid_request("invalid git remote name"));
    }
    let set_upstream = req.set_upstream;
    let workspace = resolve_session_workspace(&state, &session_id).await?;
    let result =
        tokio::task::spawn_blocking(move || push_workspace(&workspace, &remote, set_upstream))
            .await
            .map_err(|error| ApiError::WebDetailed {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                code: "gitWorkerFailed",
                message: error.to_string(),
                details: Value::Null,
            })??;
    Ok(Json(result))
}

pub async fn create_session_pr(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    body: Option<Json<GitPrRequest>>,
) -> ApiResult<Json<Value>> {
    let req = body.map(|Json(inner)| inner).unwrap_or_default();
    let workspace = resolve_session_workspace(&state, &session_id).await?;
    let result = tokio::task::spawn_blocking(move || create_pr_for_workspace(&workspace, req))
        .await
        .map_err(|error| ApiError::WebDetailed {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "gitWorkerFailed",
            message: error.to_string(),
            details: Value::Null,
        })??;
    Ok(Json(result))
}

pub async fn delete_session_worktree(
    State(state): State<AppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(query): Query<DeleteWorktreeParams>,
    body: Option<Json<DeleteWorktreeParams>>,
) -> ApiResult<Json<Value>> {
    let body_params = body.map(|Json(inner)| inner).unwrap_or_default();
    let force = query.force || body_params.force;
    let delete_branch = query.delete_branch || body_params.delete_branch;
    let workspace = resolve_session_workspace(&state, &session_id).await?;
    let result = tokio::task::spawn_blocking(move || {
        remove_linked_worktree(&workspace, force, delete_branch)
    })
    .await
    .map_err(|error| ApiError::WebDetailed {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "gitWorkerFailed",
        message: error.to_string(),
        details: Value::Null,
    })??;
    Ok(Json(result))
}

fn run_git_checked(dir: &Path, args: &[&str]) -> Result<String, ApiError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| ApiError::WebDetailed {
            status: StatusCode::BAD_GATEWAY,
            code: "gitUnavailable",
            message: format!("failed to run git: {error}"),
            details: Value::Null,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let msg = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        };
        return Err(ApiError::WebDetailed {
            status: StatusCode::BAD_REQUEST,
            code: "gitFailed",
            message: msg,
            details: Value::Null,
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn run_git_optional(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn find_in_path(binary: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(binary).is_file())
}

fn canonical_display(raw: &str) -> String {
    let path = Path::new(raw);
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

pub fn inspect_git_status(workspace: &Path) -> Result<SessionGitStatusResponse, ApiError> {
    let inside = run_git_optional(workspace, &["rev-parse", "--is-inside-work-tree"])
        .is_some_and(|v| v == "true");
    if !inside {
        return Ok(SessionGitStatusResponse {
            workspace_path: workspace.display().to_string(),
            is_git_repo: false,
            is_linked_worktree: false,
            main_repository_root: None,
            branch: None,
            base_branch: None,
            head_sha: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            staged_count: 0,
            modified_count: 0,
            untracked_count: 0,
            dirty: false,
            remote_url: None,
            gh_available: find_in_path("gh"),
            compare_url: None,
        });
    }

    let toplevel = run_git_optional(workspace, &["rev-parse", "--show-toplevel"])
        .map(|s| canonical_display(&s))
        .unwrap_or_else(|| workspace.display().to_string());
    let git_dir = run_git_optional(
        workspace,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    )
    .map(|s| canonical_display(&s));
    let common_dir = run_git_optional(
        workspace,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|s| canonical_display(&s));

    let worktree_porcelain = run_git_optional(workspace, &["worktree", "list", "--porcelain"]);
    let worktree_paths: Vec<String> = worktree_porcelain
        .as_deref()
        .unwrap_or("")
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|p| canonical_display(p.trim()))
        .collect();
    let main_repository_root = worktree_paths.first().cloned();
    let is_linked_worktree = match (&git_dir, &common_dir) {
        (Some(gd), Some(cd)) => gd != cd,
        _ => main_repository_root
            .as_deref()
            .is_some_and(|main_root| main_root != toplevel),
    };

    let branch =
        run_git_optional(workspace, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD");
    let head_sha = run_git_optional(workspace, &["rev-parse", "--short", "HEAD"]);
    let upstream = run_git_optional(
        workspace,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    );

    let (ahead, behind) = if upstream.is_some() {
        run_git_optional(
            workspace,
            &["rev-list", "--left-right", "--count", "HEAD...@{u}"],
        )
        .and_then(|raw| {
            let mut parts = raw.split_whitespace();
            let a = parts.next()?.parse::<u32>().ok()?;
            let b = parts.next()?.parse::<u32>().ok()?;
            Some((a, b))
        })
        .unwrap_or((0, 0))
    } else {
        (0, 0)
    };

    let status_out = Command::new("git")
        .args(["status", "--porcelain=v1"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    let mut staged_count = 0u32;
    let mut modified_count = 0u32;
    let mut untracked_count = 0u32;
    for line in status_out.lines() {
        if line.len() < 2 {
            continue;
        }
        let bytes = line.as_bytes();
        if bytes[0] == b'?' && bytes[1] == b'?' {
            untracked_count += 1;
        } else {
            if bytes[0] != b' ' {
                staged_count += 1;
            }
            if bytes[1] != b' ' {
                modified_count += 1;
            }
        }
    }
    let dirty = staged_count + modified_count + untracked_count > 0;

    let remote_url = run_git_optional(workspace, &["config", "--get", "remote.origin.url"]);
    let base_branch = detect_base_branch(workspace);
    let gh_available = find_in_path("gh");
    let compare_url = build_compare_url(
        remote_url.as_deref(),
        base_branch.as_deref(),
        branch.as_deref(),
    );

    Ok(SessionGitStatusResponse {
        workspace_path: toplevel,
        is_git_repo: true,
        is_linked_worktree,
        main_repository_root,
        branch,
        base_branch,
        head_sha,
        upstream,
        ahead,
        behind,
        staged_count,
        modified_count,
        untracked_count,
        dirty,
        remote_url,
        gh_available,
        compare_url,
    })
}

fn detect_base_branch(workspace: &Path) -> Option<String> {
    if let Some(origin_head) = run_git_optional(
        workspace,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        return Some(
            origin_head
                .strip_prefix("origin/")
                .unwrap_or(&origin_head)
                .to_owned(),
        );
    }
    for candidate in ["main", "master"] {
        if run_git_optional(
            workspace,
            &["show-ref", "--verify", &format!("refs/heads/{candidate}")],
        )
        .is_some()
        {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn normalize_web_remote(remote_url: &str) -> Option<String> {
    let trimmed = remote_url.trim().trim_end_matches('/');
    let without_git = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    if without_git.starts_with("https://") || without_git.starts_with("http://") {
        return Some(without_git.to_owned());
    }
    if let Some(rest) = without_git.strip_prefix("git@")
        && let Some((host, path)) = rest.split_once(':')
    {
        return Some(format!("https://{host}/{path}"));
    }
    if let Some(rest) = without_git.strip_prefix("ssh://git@")
        && let Some((host, path)) = rest.split_once('/')
    {
        return Some(format!("https://{host}/{path}"));
    }
    None
}

fn build_compare_url(
    remote_url: Option<&str>,
    base_branch: Option<&str>,
    head_branch: Option<&str>,
) -> Option<String> {
    let web_base = normalize_web_remote(remote_url?)?;
    let head = head_branch?.trim();
    if head.is_empty() {
        return None;
    }
    let base = base_branch.unwrap_or("main");
    if head == base {
        return None;
    }
    if web_base.contains("gitlab") {
        Some(format!("{web_base}/-/compare/{base}...{head}"))
    } else {
        Some(format!("{web_base}/compare/{base}...{head}?expand=1"))
    }
}

fn commit_workspace(workspace: &Path, message: &str, stage_all: bool) -> Result<Value, ApiError> {
    if stage_all {
        let _ = run_git_checked(workspace, &["add", "-A"])?;
    }
    let has_staged = Command::new("git")
        .args(["diff", "--cached", "--quiet"])
        .current_dir(workspace)
        .status()
        .map(|s| !s.success())
        .unwrap_or(false);
    if !has_staged {
        return Err(ApiError::invalid_request("no staged changes to commit"));
    }
    let _ = run_git_checked(workspace, &["commit", "-m", message])?;
    let sha = run_git_optional(workspace, &["rev-parse", "--short", "HEAD"]);
    let branch = run_git_optional(workspace, &["rev-parse", "--abbrev-ref", "HEAD"]);
    Ok(json!({
        "ok": true,
        "commitSha": sha,
        "branch": branch,
        "message": message,
    }))
}

fn push_workspace(workspace: &Path, remote: &str, set_upstream: bool) -> Result<Value, ApiError> {
    let branch = run_git_checked(workspace, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if branch == "HEAD" {
        return Err(ApiError::invalid_request(
            "cannot push from detached HEAD; checkout or create a branch first",
        ));
    }
    if set_upstream {
        let _ = run_git_checked(workspace, &["push", "-u", remote, &branch])?;
    } else {
        let _ = run_git_checked(workspace, &["push", remote, &branch])?;
    }
    Ok(json!({
        "ok": true,
        "remote": remote,
        "branch": branch,
    }))
}

fn create_pr_for_workspace(workspace: &Path, req: GitPrRequest) -> Result<Value, ApiError> {
    let status = inspect_git_status(workspace)?;
    if !status.is_git_repo {
        return Err(ApiError::invalid_request(
            "session workspace is not a git repository",
        ));
    }
    let base = req
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(status.base_branch.as_deref());
    let fallback_compare =
        build_compare_url(status.remote_url.as_deref(), base, status.branch.as_deref())
            .or(status.compare_url.clone());

    if status.gh_available {
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(status.branch.as_deref())
            .unwrap_or("Update from Pharos session");
        let body = req.body.as_deref().unwrap_or("");
        let mut args: Vec<&str> = vec!["pr", "create", "--title", title, "--body", body];
        if let Some(base_branch) = base {
            args.push("--base");
            args.push(base_branch);
        }
        if req.draft {
            args.push("--draft");
        }
        if let Ok(output) = Command::new("gh")
            .args(&args)
            .current_dir(workspace)
            .output()
            && output.status.success()
        {
            let url = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok(json!({
                "ok": true,
                "created": true,
                "method": "gh",
                "url": url,
                "compareUrl": fallback_compare,
            }));
        }
    }

    if let Some(compare_url) = fallback_compare {
        return Ok(json!({
            "ok": true,
            "created": false,
            "method": "compareUrl",
            "url": null,
            "compareUrl": compare_url,
            "detail": "gh CLI unavailable or not authenticated; open compareUrl to finish creating the PR",
        }));
    }

    Err(ApiError::WebDetailed {
        status: StatusCode::BAD_REQUEST,
        code: "noRemote",
        message: "cannot create pull request: no remote/compare URL configured".into(),
        details: Value::Null,
    })
}

fn remove_linked_worktree(
    workspace: &Path,
    force: bool,
    delete_branch: bool,
) -> Result<Value, ApiError> {
    let status = inspect_git_status(workspace)?;
    if !status.is_git_repo {
        return Err(ApiError::invalid_request(
            "session workspace is not a git repository",
        ));
    }
    if !status.is_linked_worktree {
        return Err(ApiError::WebDetailed {
            status: StatusCode::BAD_REQUEST,
            code: "primaryWorktree",
            message: "refusing to delete the primary repository checkout".into(),
            details: Value::Null,
        });
    }
    let Some(main_root) = status.main_repository_root.as_deref() else {
        return Err(ApiError::WebDetailed {
            status: StatusCode::BAD_REQUEST,
            code: "primaryWorktree",
            message: "cannot determine main repository root for worktree".into(),
            details: Value::Null,
        });
    };
    if status.dirty && !force {
        return Err(ApiError::WebDetailed {
            status: StatusCode::CONFLICT,
            code: "worktreeDirty",
            message: "worktree has uncommitted changes; pass force=true to remove anyway".into(),
            details: Value::Null,
        });
    }

    let main_path = Path::new(main_root);
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&status.workspace_path);
    let _ = run_git_checked(main_path, &args)?;

    let mut branch_deleted = false;
    if delete_branch && let Some(branch) = status.branch.as_deref() {
        let flag = if force { "-D" } else { "-d" };
        if run_git_checked(main_path, &["branch", flag, branch]).is_ok() {
            branch_deleted = true;
        }
    }

    Ok(json!({
        "ok": true,
        "removedPath": status.workspace_path,
        "branch": status.branch,
        "branchDeleted": branch_deleted,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn linked_worktree_status_commit_compare_url_and_safe_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("main-repo");
        let bare = root.path().join("remote.git");
        let worktree = root.path().join("wt-feature");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        std::fs::write(repo.join("README.md"), "# Pharos\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);

        git(root.path(), &["init", "--bare", bare.to_str().unwrap()]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:pai/pharos-demo.git",
            ],
        );
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/g6-loop",
                worktree.to_str().unwrap(),
            ],
        );

        // Primary checkout must refuse deletion.
        let main_err = remove_linked_worktree(&repo, true, false).unwrap_err();
        assert!(matches!(
            main_err,
            ApiError::WebDetailed {
                code: "primaryWorktree",
                ..
            }
        ));

        // Modify file in linked worktree.
        std::fs::write(worktree.join("notes.txt"), "hello worktree\n").unwrap();
        let status = inspect_git_status(&worktree).unwrap();
        assert!(status.is_git_repo);
        assert!(status.is_linked_worktree);
        assert!(status.dirty);
        assert_eq!(status.untracked_count, 1);
        assert_eq!(status.branch.as_deref(), Some("feat/g6-loop"));
        assert_eq!(
            status.compare_url.as_deref(),
            Some("https://github.com/pai/pharos-demo/compare/main...feat/g6-loop?expand=1")
        );

        // Dirty removal without force refuses cleanly.
        let dirty_err = remove_linked_worktree(&worktree, false, false).unwrap_err();
        assert!(matches!(
            dirty_err,
            ApiError::WebDetailed {
                code: "worktreeDirty",
                ..
            }
        ));

        // Commit, verify clean, push to local bare remote, then delete worktree + branch.
        let committed = commit_workspace(&worktree, "feat: add worktree note", true).unwrap();
        assert_eq!(committed["ok"], true);
        let after_commit = inspect_git_status(&worktree).unwrap();
        assert!(!after_commit.dirty);

        // Repoint origin to bare repo to exercise real push.
        git(
            &worktree,
            &["remote", "set-url", "origin", bare.to_str().unwrap()],
        );
        let pushed = push_workspace(&worktree, "origin", true).unwrap();
        assert_eq!(pushed["ok"], true);
        assert_eq!(pushed["branch"], "feat/g6-loop");

        let removed = remove_linked_worktree(&worktree, false, true).unwrap();
        assert_eq!(removed["ok"], true);
        assert_eq!(removed["branchDeleted"], true);
        assert!(!worktree.exists());
    }
}
