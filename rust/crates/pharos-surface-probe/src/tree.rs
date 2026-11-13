//! Host-derived project-tree probe (REPORT §8): cwd/roots + immediate entry count.
//!
//! Only metadata is exposed here; the full lazy tree is served by the session
//! layer's `query_tree` (which owns path-escape checks and depth caps).

use pharos_protocol::session_surface::ProjectTreeSection;
use std::fs;
use std::io;
use std::path::Path;

/// One directory entry as seen by the probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeDirEntry {
    pub name: String,
    /// Display path joined onto the probed root.
    pub path: String,
    /// `dir | file | symlink` (the frozen `FileTreeNode` vocabulary).
    pub kind: String,
    pub size: Option<u64>,
}

/// Directory entries of `root`, directories first then files, each group by name.
///
/// Symlinks are reported as `symlink` and never followed; sockets/FIFOs/devices are
/// skipped because the contract only has `dir|file|symlink`.
pub fn list_dir_entries(root: &Path) -> io::Result<Vec<ProbeDirEntry>> {
    let mut entries: Vec<ProbeDirEntry> = Vec::new();
    for entry in fs::read_dir(root)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = metadata.file_type();
        let (kind, size) = if file_type.is_symlink() {
            ("symlink".to_owned(), None)
        } else if file_type.is_dir() {
            ("dir".to_owned(), None)
        } else if file_type.is_file() {
            ("file".to_owned(), Some(metadata.len()))
        } else {
            continue;
        };
        entries.push(ProbeDirEntry {
            name,
            path: path.to_string_lossy().into_owned(),
            kind,
            size,
        });
    }
    entries.sort_by(|left, right| {
        let left_is_file = left.kind == "file";
        let right_is_file = right.kind == "file";
        left_is_file
            .cmp(&right_is_file)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

/// Build the small `ProjectTreeSection` for a session cwd.
///
/// `entry_count` is the number of immediate entries (an honest, cheap summary); the
/// tree itself is lazy. `worktree` is left absent — only a git probe can prove it.
pub fn project_tree_section(root: &Path) -> ProjectTreeSection {
    let root_string = root.to_string_lossy().into_owned();
    let entry_count = fs::read_dir(root)
        .ok()
        .map(|entries| entries.filter(|entry| entry.is_ok()).count() as u64);
    ProjectTreeSection {
        roots: vec![root_string.clone()],
        cwd: Some(root_string),
        worktree: None,
        entry_count,
        ..ProjectTreeSection::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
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

    #[test]
    fn lists_directories_before_files() {
        let dir = scratch_dir("tree");
        if fs::create_dir_all(dir.join("src")).is_err() {
            return;
        }
        if fs::write(dir.join("notes.md"), "hello\n").is_err() {
            return;
        }
        let entries = list_dir_entries(&dir).expect("temp dir lists");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "src");
        assert_eq!(entries[0].kind, "dir");
        assert_eq!(entries[0].size, None);
        assert_eq!(entries[1].name, "notes.md");
        assert_eq!(entries[1].kind, "file");
        assert_eq!(entries[1].size, Some(6));

        let section = project_tree_section(&dir);
        assert_eq!(section.entry_count, Some(2));
        assert_eq!(section.cwd.as_deref(), Some(dir.to_string_lossy().as_ref()));
        assert_eq!(section.roots.len(), 1);
        assert_eq!(section.worktree, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_root_still_returns_a_section_without_count() {
        let section = project_tree_section(Path::new("/definitely/not/a/real/root"));
        assert_eq!(section.entry_count, None);
        assert_eq!(section.cwd.as_deref(), Some("/definitely/not/a/real/root"));
        assert!(list_dir_entries(Path::new("/definitely/not/a/real/root")).is_err());
    }
}
