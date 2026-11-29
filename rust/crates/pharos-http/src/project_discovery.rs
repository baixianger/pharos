//! Project auto-discovery on a Node (ADR-0003, 2026-11-29 revision).
//!
//! Safety and scope:
//! - Starts only from directories that agent sessions on this machine already
//!   ran in (`workspacePath`); never walks `$HOME` or any tree recursively.
//! - Read-only: inspects `.git` metadata with plain bounded file reads; never
//!   spawns `git`, never writes.
//! - Remote URLs are normalized and stripped of userinfo, query and fragment,
//!   so tokens embedded in `https://user:token@host/...` never leave the Node.
//! - A repository at `$HOME` itself (dotfiles) is ignored as a project root.
//! - Output is display metadata. It does not register a tenant Project.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

use pharos_api::{DiscoveredProject, SessionSummary};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const MAX_ANCESTORS: usize = 64;
const MAX_META_BYTES: u64 = 256 * 1024;
pub const MAX_PROJECTS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitInfo {
    root: PathBuf,
    kind: &'static str,
    branch: Option<String>,
    remote: Option<(String, String)>,
}

#[derive(Default)]
struct Acc {
    name: String,
    kind: &'static str,
    remote: Option<(String, String)>,
    branch: Option<String>,
    sessions: u32,
    last: Option<(OffsetDateTime, String)>,
    agents: BTreeSet<String>,
}

/// Group session workspaces into discovered project locations.
pub fn discover_projects(sessions: &[SessionSummary], home: Option<&Path>) -> Vec<DiscoveredProject> {
    let mut by_cwd: HashMap<String, Option<(PathBuf, Option<GitInfo>)>> = HashMap::new();
    let mut acc: HashMap<PathBuf, Acc> = HashMap::new();
    for session in sessions {
        let cwd = session.workspace_path.trim();
        if cwd.is_empty() || !cwd.starts_with('/') {
            continue;
        }
        let resolved = by_cwd
            .entry(cwd.to_owned())
            .or_insert_with(|| resolve_location(Path::new(cwd), home))
            .clone();
        let Some((path, git)) = resolved else {
            continue;
        };
        let entry = acc.entry(path.clone()).or_insert_with(|| Acc {
            name: display_name(&path),
            kind: git.as_ref().map_or("folder", |g| g.kind),
            remote: git.as_ref().and_then(|g| g.remote.clone()),
            branch: git.as_ref().and_then(|g| g.branch.clone()),
            ..Acc::default()
        });
        entry.sessions = entry.sessions.saturating_add(1);
        if !session.agent_type.trim().is_empty() {
            entry.agents.insert(session.agent_type.clone());
        }
        if let Ok(at) = OffsetDateTime::parse(&session.updated_at, &Rfc3339)
            && entry.last.as_ref().is_none_or(|(prev, _)| at > *prev)
        {
            entry.last = Some((at, session.updated_at.clone()));
        }
    }
    let mut out: Vec<(Option<OffsetDateTime>, DiscoveredProject)> = acc
        .into_iter()
        .map(|(path, a)| {
            let (remote_key, remote_url) = match a.remote {
                Some((k, u)) => (Some(k), Some(u)),
                None => (None, None),
            };
            (
                a.last.as_ref().map(|(t, _)| *t),
                DiscoveredProject {
                    path: path.to_string_lossy().into_owned(),
                    name: a.name,
                    remote_key,
                    remote_url,
                    branch: a.branch,
                    kind: a.kind.to_owned(),
                    session_count: a.sessions,
                    last_active_at: a.last.map(|(_, s)| s),
                    agent_types: a.agents.into_iter().collect(),
                },
            )
        })
        .collect();
    out.sort_by(|(at, a), (bt, b)| bt.cmp(at).then_with(|| a.path.cmp(&b.path)));
    out.truncate(MAX_PROJECTS);
    out.into_iter().map(|(_, p)| p).collect()
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Resolve one session directory to its project location. `None` when the
/// directory no longer exists or is the filesystem root.
fn resolve_location(cwd: &Path, home: Option<&Path>) -> Option<(PathBuf, Option<GitInfo>)> {
    if !cwd.is_absolute() || cwd.parent().is_none() || !cwd.is_dir() {
        return None;
    }
    let git = inspect_git(cwd, home);
    let path = git.as_ref().map_or_else(|| cwd.to_path_buf(), |g| g.root.clone());
    Some((path, git))
}

fn inspect_git(start: &Path, home: Option<&Path>) -> Option<GitInfo> {
    for dir in start.ancestors().take(MAX_ANCESTORS) {
        if home.is_some_and(|h| h == dir) || dir.parent().is_none() {
            return None;
        }
        let dotgit = dir.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dotgit) else {
            continue;
        };
        let (gitdir, kind) = if meta.is_dir() {
            (dotgit, "git")
        } else if meta.is_file() {
            let text = read_small(&dotgit)?;
            let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            let target = Path::new(target);
            let gitdir = if target.is_absolute() {
                target.to_path_buf()
            } else {
                dir.join(target)
            };
            (gitdir, "worktree")
        } else {
            return None;
        };
        let common = read_small(&gitdir.join("commondir"))
            .map(|c| {
                let c = Path::new(c.trim());
                if c.is_absolute() {
                    c.to_path_buf()
                } else {
                    gitdir.join(c)
                }
            });
        // A `.git` file without `commondir` is a submodule checkout, not a linked worktree.
        let kind = if kind == "worktree" && common.is_none() { "git" } else { kind };
        let common = common.unwrap_or_else(|| gitdir.clone());
        let branch = read_small(&gitdir.join("HEAD")).and_then(|h| {
            h.trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::to_owned)
                .filter(|b| !b.is_empty())
        });
        let remote = read_small(&common.join("config"))
            .and_then(|c| pick_remote(&c))
            .and_then(|u| normalize_remote(&u));
        return Some(GitInfo {
            root: dir.to_path_buf(),
            kind,
            branch,
            remote,
        });
    }
    None
}

fn read_small(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_META_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

/// `origin` URL if present, else the first remote with a URL.
fn pick_remote(config: &str) -> Option<String> {
    let mut current: Option<String> = None;
    let mut first: Option<String> = None;
    let mut origin: Option<String> = None;
    for raw in config.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            current = line
                .strip_prefix("[remote")
                .and_then(|r| r.trim().strip_suffix(']'))
                .map(|r| r.trim().trim_matches('"').to_owned());
            continue;
        }
        let Some(name) = current.as_deref() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let value = value.trim().trim_matches('"').to_owned();
        if value.is_empty() {
            continue;
        }
        if name == "origin" && origin.is_none() {
            origin = Some(value.clone());
        }
        if first.is_none() {
            first = Some(value);
        }
    }
    origin.or(first)
}

/// Normalize a Git remote to `(key, display_url)`.
///
/// `key` is `host/path` (lower-cased for well-known case-insensitive hosts,
/// without `.git`); `display_url` never contains userinfo, query or fragment.
/// Local-path remotes return `None`: they do not identify a shared repository.
pub fn normalize_remote(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, host, port, path) = if let Some((scheme, rest)) = raw.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "https" | "http" | "ssh" | "git" | "git+ssh" | "ssh+git") {
            return None;
        }
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
            _ => (hostport, None),
        };
        (scheme, host.to_owned(), port.map(str::to_owned), path.to_owned())
    } else {
        // scp-like `user@host:owner/repo.git`; a leading `/` or `.` is a local path.
        if raw.starts_with('/') || raw.starts_with('.') || raw.starts_with('~') {
            return None;
        }
        let (authority, path) = raw.split_once(':')?;
        if authority.contains('/') || path.starts_with("//") {
            return None;
        }
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        ("ssh".to_owned(), host.to_owned(), None, path.to_owned())
    };
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':'))
    {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
    if path.is_empty() || path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return None;
    }
    let case_insensitive = matches!(host.as_str(), "github.com" | "gitlab.com" | "bitbucket.org");
    let key_path = if case_insensitive { path.to_ascii_lowercase() } else { path.to_owned() };
    let key = format!("{host}/{key_path}");
    let display_host = match &port {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let display = format!("{scheme}://{display_host}/{path}.git");
    Some((key, display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_api::SessionActivityStatus;

    fn session(id: &str, cwd: &str, agent: &str, at: &str) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            machine_id: "local".into(),
            agent_type: agent.into(),
            workspace_path: cwd.into(),
            title: String::new(),
            status: SessionActivityStatus::Idle,
            latest_message_preview: None,
            updated_at: at.into(),
            avatar_seed: id.into(),
            inventory_stale: None,
            connection_route: None,
            archived: false,
            archived_at: None,
            provenance: None,
            native_id: None,
            resume_command: None,
            model: None,
            tokens_used: None,
        }
    }

    #[test]
    fn normalizes_common_remote_forms_to_one_key() {
        let forms = [
            "git@github.com:Pai/Pharos.git",
            "https://github.com/pai/pharos",
            "https://user:ghp_secret@github.com/pai/pharos.git/",
            "ssh://git@github.com/pai/pharos.git",
            "ssh://git@GitHub.com:22/pai/pharos.git",
        ];
        for form in forms {
            let (key, display) = normalize_remote(form).unwrap_or_else(|| panic!("{form}"));
            assert_eq!(key, "github.com/pai/pharos", "{form}");
            assert!(!display.contains('@') && !display.contains("secret"), "{display}");
        }
        assert_eq!(
            normalize_remote("https://git.example.com:8443/Team/App.git?x=1#f").unwrap(),
            ("git.example.com/Team/App".into(), "https://git.example.com:8443/Team/App.git".into())
        );
    }

    #[test]
    fn rejects_local_and_malformed_remotes() {
        for bad in ["", "/srv/git/repo.git", "./repo", "~/repo", "file:///srv/repo.git", "https://github.com/", "https://github.com/a/../b", "git@host:", "has space:repo"] {
            assert!(normalize_remote(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn picks_origin_over_other_remotes() {
        let config = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/up/repo.git\n[remote \"origin\"]\n\turl = git@github.com:me/repo.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        assert_eq!(pick_remote(config).as_deref(), Some("git@github.com:me/repo.git"));
        assert_eq!(pick_remote("[remote \"fork\"]\nurl = https://x.test/a/b\n").as_deref(), Some("https://x.test/a/b"));
        assert_eq!(pick_remote("[core]\nurl = nope\n"), None);
    }

    #[test]
    fn groups_sessions_by_repo_root_worktree_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // Main checkout with origin.
        let main = root.join("pharos");
        std::fs::create_dir_all(main.join(".git/worktrees/feature")).unwrap();
        std::fs::create_dir_all(main.join("rust/crates")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            main.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://bot:token123@github.com/Pai/pharos.git\n",
        )
        .unwrap();
        // Linked worktree pointing at the main repository.
        let wt = root.join("pharos-feature");
        std::fs::create_dir_all(&wt).unwrap();
        let wt_gitdir = main.join(".git/worktrees/feature");
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_gitdir.display())).unwrap();
        std::fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(wt_gitdir.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        // Plain folder and a home-level dotfiles repo that must not swallow children.
        let notes = root.join("home/notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(root.join("home/.git")).unwrap();

        let sessions = vec![
            session("a", &main.display().to_string(), "codex", "2026-11-28T10:00:00Z"),
            session("b", &main.join("rust/crates").display().to_string(), "claude", "2026-11-29T10:00:00Z"),
            session("c", &wt.display().to_string(), "cursor-acp", "2026-11-27T10:00:00Z"),
            session("d", &notes.display().to_string(), "codex", "2026-11-26T10:00:00+01:00"),
            session("e", &root.join("gone").display().to_string(), "codex", "2026-11-29T11:00:00Z"),
            session("f", "relative/path", "codex", "2026-11-29T11:00:00Z"),
        ];
        let home = root.join("home");
        let projects = discover_projects(&sessions, Some(&home));
        let paths: Vec<_> = projects.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                main.to_str().unwrap(),
                wt.to_str().unwrap(),
                notes.to_str().unwrap(),
            ]
        );
        let p = &projects[0];
        assert_eq!(p.kind, "git");
        assert_eq!(p.session_count, 2);
        assert_eq!(p.branch.as_deref(), Some("main"));
        assert_eq!(p.remote_key.as_deref(), Some("github.com/pai/pharos"));
        assert_eq!(p.remote_url.as_deref(), Some("https://github.com/Pai/pharos.git"));
        assert_eq!(p.last_active_at.as_deref(), Some("2026-11-29T10:00:00Z"));
        assert_eq!(p.agent_types, vec!["claude".to_string(), "codex".to_string()]);
        let w = &projects[1];
        assert_eq!(w.kind, "worktree");
        assert_eq!(w.branch.as_deref(), Some("feature"));
        assert_eq!(w.remote_key, p.remote_key, "worktree shares the main repo remote");
        let n = &projects[2];
        assert_eq!(n.kind, "folder");
        assert!(n.remote_key.is_none());
        let encoded = serde_json::to_string(&projects).unwrap();
        assert!(!encoded.contains("token123") && !encoded.contains("bot:"));
    }
}
