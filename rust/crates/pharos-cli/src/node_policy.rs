//! Node Capability Policy and Authorized Roots.
//!
//! Design: ADR-0008 (the Node is the final gate; a server-mirrored policy is
//! advisory) and ADR-0009 item 1. Before executing any operation dispatched by
//! the Server, the Node asks this policy whether the capability is enabled and
//! whether the target path stays inside an Authorized Root.
//!
//! Path rules, all fail-closed:
//! * the requested path must be absolute and contain no `..` component;
//! * the longest existing prefix is canonicalized (resolving symlinks) and the
//!   not-yet-existing tail is appended, so a symlink inside a root that points
//!   outside it is rejected;
//! * containment is checked component-wise (`/data/root-evil` is not inside
//!   `/data/root`);
//! * a dangling symlink is rejected, because creating through it would write
//!   outside the root;
//! * the filesystem root and non-directories are never valid roots.
//!
//! Limit: this is a check-then-use decision. Callers that create the returned
//! path must still anchor directory traversal to open descriptors and reject
//! symlinks in every component. The fs/project operations do this in
//! `node_connect::authorized_directories`; final-component `O_NOFOLLOW` alone
//! does not protect ancestors. Path admission is not a Provider or process
//! sandbox; `shell.exec` is off by default.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt;
#[cfg(unix)]
use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const POLICY_FILE_LIMIT: u64 = 65_536;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    FsBrowse,
    ProjectCreate,
    SessionCreate,
    SessionChat,
    ShellExec,
    DesktopControl,
}

impl Capability {
    pub const ALL: [Capability; 6] = [
        Capability::FsBrowse,
        Capability::ProjectCreate,
        Capability::SessionCreate,
        Capability::SessionChat,
        Capability::ShellExec,
        Capability::DesktopControl,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Capability::FsBrowse => "fs.browse",
            Capability::ProjectCreate => "project.create",
            Capability::SessionCreate => "session.create",
            Capability::SessionChat => "session.chat",
            Capability::ShellExec => "shell.exec",
            Capability::DesktopControl => "desktop.control",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyError {
    CapabilityDisabled(Capability),
    NotAbsolute,
    ParentTraversal,
    OutsideRoots,
    BadRoot,
    Unresolvable,
    BadConfig,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::CapabilityDisabled(c) => {
                write!(f, "capability {} is disabled", c.as_str())
            }
            PolicyError::NotAbsolute => f.write_str("path must be absolute"),
            PolicyError::ParentTraversal => f.write_str("path must not contain .."),
            PolicyError::OutsideRoots => f.write_str("path is outside the authorized roots"),
            PolicyError::BadRoot => f.write_str("invalid authorized root"),
            PolicyError::Unresolvable => f.write_str("path could not be resolved safely"),
            PolicyError::BadConfig => f.write_str("invalid node policy configuration"),
        }
    }
}

impl std::error::Error for PolicyError {}

#[derive(Clone, Debug)]
pub struct CapabilityPolicy {
    roots: Vec<PathBuf>,
    enabled: BTreeSet<Capability>,
}

impl CapabilityPolicy {
    /// Every root must be absolute, exist, resolve to a directory, and not be the
    /// filesystem root. Roots are stored in canonical form.
    pub fn new(
        roots: &[PathBuf],
        enabled: impl IntoIterator<Item = Capability>,
    ) -> Result<Self, PolicyError> {
        let mut canonical = Vec::with_capacity(roots.len());
        for root in roots {
            let resolved = canonicalize_root(root)?;
            if !canonical.contains(&resolved) {
                canonical.push(resolved);
            }
        }
        Ok(Self {
            roots: canonical,
            enabled: enabled.into_iter().collect(),
        })
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn to_json(&self) -> serde_json::Value {
        let roots: Vec<String> = self
            .roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect();
        serde_json::json!({
            "roots": roots,
            "enabled": self.enabled_names(),
        })
    }

    pub fn load_from_file(path: &Path) -> Result<Self, PolicyError> {
        if !path.is_absolute() {
            return Err(PolicyError::NotAbsolute);
        }
        #[cfg(unix)]
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| PolicyError::BadConfig)?;
        #[cfg(windows)]
        let file = pharos_platform::open_private_file(path).map_err(|_| PolicyError::BadConfig)?;
        let meta = file.metadata().map_err(|_| PolicyError::BadConfig)?;
        #[cfg(unix)]
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.len() > POLICY_FILE_LIMIT
        {
            return Err(PolicyError::BadConfig);
        }
        #[cfg(windows)]
        if meta.len() > POLICY_FILE_LIMIT {
            return Err(PolicyError::BadConfig);
        }
        let mut data = Vec::new();
        file.take(POLICY_FILE_LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| PolicyError::BadConfig)?;
        if data.len() as u64 > POLICY_FILE_LIMIT {
            return Err(PolicyError::BadConfig);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&data).map_err(|_| PolicyError::BadConfig)?;
        Self::from_json(&value)
    }

    #[cfg(unix)]
    pub fn save_to_file(&self, path: &Path) -> Result<(), PolicyError> {
        if !path.is_absolute() {
            return Err(PolicyError::NotAbsolute);
        }
        let parent = path.parent().ok_or(PolicyError::BadConfig)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or(PolicyError::BadConfig)?;
        match std::fs::symlink_metadata(parent) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(|_| PolicyError::BadConfig)?;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                    .map_err(|_| PolicyError::BadConfig)?;
            }
            Err(_) => return Err(PolicyError::BadConfig),
        }
        let parent_meta = std::fs::symlink_metadata(parent).map_err(|_| PolicyError::BadConfig)?;
        if !parent_meta.is_dir()
            || parent_meta.file_type().is_symlink()
            || parent_meta.uid() != unsafe { libc::geteuid() }
        {
            return Err(PolicyError::BadConfig);
        }
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file()
                    || meta.file_type().is_symlink()
                    || meta.uid() != unsafe { libc::geteuid() }
                {
                    return Err(PolicyError::BadConfig);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(PolicyError::BadConfig),
        }
        let bytes =
            serde_json::to_vec_pretty(&self.to_json()).map_err(|_| PolicyError::BadConfig)?;
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp_path)
            .map_err(|_| PolicyError::BadConfig)?;
        let result = (|| -> std::io::Result<()> {
            file.write_all(&bytes)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp_path, path)?;
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(parent)?
                .sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp_path);
            return Err(PolicyError::BadConfig);
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn save_to_file(&self, path: &Path) -> Result<(), PolicyError> {
        if !path.is_absolute() {
            return Err(PolicyError::NotAbsolute);
        }
        let parent = path.parent().ok_or(PolicyError::BadConfig)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or(PolicyError::BadConfig)?;
        pharos_platform::create_private_dir(parent).map_err(|_| PolicyError::BadConfig)?;
        let dir =
            pharos_platform::PrivateDirectory::open(parent).map_err(|_| PolicyError::BadConfig)?;
        match dir.open_file(name, false) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(PolicyError::BadConfig),
        }
        let bytes =
            serde_json::to_vec_pretty(&self.to_json()).map_err(|_| PolicyError::BadConfig)?;
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = format!(".policy.{}.{}.tmp", std::process::id(), seq);
        let mut file = dir.create_file(&temp).map_err(|_| PolicyError::BadConfig)?;
        let result = (|| -> std::io::Result<()> {
            file.write_all(&bytes)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            dir.rename_replace(&file, name)
        })();
        if result.is_err() {
            let _ = dir.remove_file(&file);
            return Err(PolicyError::BadConfig);
        }
        Ok(())
    }

    pub fn allow_root(&mut self, root: &Path) -> Result<PathBuf, PolicyError> {
        let resolved = canonicalize_root(root)?;
        if !self.roots.contains(&resolved) {
            self.roots.push(resolved.clone());
        }
        Ok(resolved)
    }

    pub fn revoke_root(&mut self, root: &Path) -> Result<bool, PolicyError> {
        if !root.is_absolute() {
            return Err(PolicyError::BadRoot);
        }
        let canonical = std::fs::canonicalize(root).ok();
        let before = self.roots.len();
        self.roots.retain(|existing| {
            existing != root && canonical.as_ref().is_none_or(|c| existing != c)
        });
        Ok(self.roots.len() != before)
    }

    pub fn enable(&mut self, capability: Capability) {
        self.enabled.insert(capability);
    }

    pub fn disable(&mut self, capability: Capability) {
        self.enabled.remove(&capability);
    }

    /// Everything except `shell.exec`, which is opt-in only.
    pub fn with_defaults(roots: &[PathBuf]) -> Result<Self, PolicyError> {
        Self::new(
            roots,
            [
                Capability::FsBrowse,
                Capability::ProjectCreate,
                Capability::SessionCreate,
                Capability::SessionChat,
            ],
        )
    }

    /// Build a policy from its configuration file contents:
    /// `{"roots": ["/abs/dir", ...], "enabled": ["fs.browse", ...]}`.
    /// `roots` is required. `enabled` is optional; when absent the defaults apply
    /// (everything except `shell.exec`), and `shell.exec` is on only if listed.
    /// Unknown keys or capability names are errors, never ignored.
    pub fn from_json(config: &serde_json::Value) -> Result<Self, PolicyError> {
        let object = config.as_object().ok_or(PolicyError::BadConfig)?;
        if object.keys().any(|key| key != "roots" && key != "enabled") {
            return Err(PolicyError::BadConfig);
        }
        let roots = object
            .get("roots")
            .and_then(|value| value.as_array())
            .ok_or(PolicyError::BadConfig)?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or(PolicyError::BadConfig)
            })
            .collect::<Result<Vec<PathBuf>, PolicyError>>()?;
        match object.get("enabled") {
            None => Self::with_defaults(&roots),
            Some(value) => {
                let names = value.as_array().ok_or(PolicyError::BadConfig)?;
                let mut enabled = Vec::with_capacity(names.len());
                for name in names {
                    let capability = name
                        .as_str()
                        .and_then(Capability::parse)
                        .ok_or(PolicyError::BadConfig)?;
                    enabled.push(capability);
                }
                Self::new(&roots, enabled)
            }
        }
    }

    pub fn allows(&self, capability: Capability) -> bool {
        self.enabled.contains(&capability)
    }

    /// Capability names for the read-only summary synced to the Server.
    pub fn enabled_names(&self) -> Vec<&'static str> {
        self.enabled.iter().map(|c| c.as_str()).collect()
    }

    /// Returns the canonical path to use, or why the request is refused.
    pub fn authorize_path(
        &self,
        capability: Capability,
        requested: &Path,
    ) -> Result<PathBuf, PolicyError> {
        if !self.allows(capability) {
            return Err(PolicyError::CapabilityDisabled(capability));
        }
        if !requested.is_absolute() {
            return Err(PolicyError::NotAbsolute);
        }
        if requested
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(PolicyError::ParentTraversal);
        }
        let resolved = resolve(requested)?;
        if self.roots.iter().any(|root| resolved.starts_with(root)) {
            Ok(resolved)
        } else {
            Err(PolicyError::OutsideRoots)
        }
    }
}

fn canonicalize_root(root: &Path) -> Result<PathBuf, PolicyError> {
    if !root.is_absolute() {
        return Err(PolicyError::BadRoot);
    }
    let resolved = std::fs::canonicalize(root).map_err(|_| PolicyError::BadRoot)?;
    if !resolved.is_dir() || resolved.parent().is_none() {
        return Err(PolicyError::BadRoot);
    }
    Ok(resolved)
}

/// Canonicalize the longest existing prefix and append the missing tail.
fn resolve(path: &Path) -> Result<PathBuf, PolicyError> {
    let mut existing = path.to_path_buf();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        match std::fs::canonicalize(&existing) {
            Ok(base) => {
                let mut resolved = base;
                for part in tail.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A dangling symlink also reports NotFound; creating through it
                // would land outside the root, so refuse it.
                if std::fs::symlink_metadata(&existing).is_ok() {
                    return Err(PolicyError::Unresolvable);
                }
                let name = existing
                    .file_name()
                    .ok_or(PolicyError::Unresolvable)?
                    .to_owned();
                tail.push(name);
                if !existing.pop() {
                    return Err(PolicyError::Unresolvable);
                }
            }
            Err(_) => return Err(PolicyError::Unresolvable),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    /// (guard, root, outside), all canonical so comparisons survive macOS `/var`.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        (dir, root, outside)
    }

    fn policy(root: &Path) -> CapabilityPolicy {
        CapabilityPolicy::with_defaults(&[root.to_path_buf()]).unwrap()
    }

    #[test]
    fn existing_and_new_paths_inside_a_root_are_allowed() {
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        fs::create_dir(root.join("proj")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("proj"))
                .unwrap(),
            root.join("proj")
        );
        // project.create targets a path that does not exist yet.
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &root.join("new/deeper"))
                .unwrap(),
            root.join("new/deeper")
        );
        assert_eq!(p.authorize_path(Capability::FsBrowse, &root).unwrap(), root);
    }

    #[test]
    fn outside_sibling_and_prefix_lookalike_are_refused() {
        let (_guard, root, outside) = setup();
        let p = policy(&root);
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &outside),
            Err(PolicyError::OutsideRoots)
        );
        let lookalike = root.parent().unwrap().join("root-evil");
        fs::create_dir(&lookalike).unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &lookalike),
            Err(PolicyError::OutsideRoots)
        );
    }

    #[test]
    fn parent_traversal_and_relative_paths_are_refused() {
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("a/../..")),
            Err(PolicyError::ParentTraversal)
        );
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, Path::new("relative/dir")),
            Err(PolicyError::NotAbsolute)
        );
    }

    #[test]
    fn symlink_escape_is_refused_even_for_new_children() {
        let (_guard, root, outside) = setup();
        let p = policy(&root);
        let link = root.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &link),
            Err(PolicyError::OutsideRoots)
        );
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &link.join("new")),
            Err(PolicyError::OutsideRoots)
        );
    }

    #[test]
    fn symlink_staying_inside_the_root_is_allowed() {
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        fs::create_dir(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("alias"))
                .unwrap(),
            root.join("real")
        );
    }

    #[test]
    fn dangling_symlink_is_refused() {
        let (_guard, root, outside) = setup();
        let p = policy(&root);
        std::os::unix::fs::symlink(outside.join("missing"), root.join("dangling")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &root.join("dangling")),
            Err(PolicyError::Unresolvable)
        );
    }

    #[test]
    fn unresolvable_shapes_fail_closed() {
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        // A regular file in the middle of the path is not a directory.
        fs::write(root.join("file"), b"x").unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("file/child")),
            Err(PolicyError::Unresolvable)
        );
        // A symlink loop cannot be resolved.
        std::os::unix::fs::symlink(root.join("b"), root.join("a")).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("b")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("a")),
            Err(PolicyError::Unresolvable)
        );
    }

    #[test]
    fn shell_exec_is_off_by_default_and_other_capabilities_are_checked() {
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        assert!(!p.allows(Capability::ShellExec));
        assert_eq!(
            p.authorize_path(Capability::ShellExec, &root),
            Err(PolicyError::CapabilityDisabled(Capability::ShellExec))
        );
        let enabled = CapabilityPolicy::new(&[root.clone()], [Capability::ShellExec]).unwrap();
        assert!(enabled.authorize_path(Capability::ShellExec, &root).is_ok());
        assert_eq!(
            enabled.authorize_path(Capability::FsBrowse, &root),
            Err(PolicyError::CapabilityDisabled(Capability::FsBrowse))
        );
    }

    #[test]
    fn invalid_roots_are_rejected() {
        let (_guard, root, _outside) = setup();
        assert_eq!(
            CapabilityPolicy::with_defaults(&[PathBuf::from("/")]).unwrap_err(),
            PolicyError::BadRoot
        );
        assert_eq!(
            CapabilityPolicy::with_defaults(&[PathBuf::from("relative")]).unwrap_err(),
            PolicyError::BadRoot
        );
        assert_eq!(
            CapabilityPolicy::with_defaults(&[root.join("missing")]).unwrap_err(),
            PolicyError::BadRoot
        );
        let file = root.join("file");
        fs::write(&file, b"x").unwrap();
        assert_eq!(
            CapabilityPolicy::with_defaults(&[file]).unwrap_err(),
            PolicyError::BadRoot
        );
    }

    #[test]
    fn configuration_is_strict_and_shell_exec_is_opt_in() {
        let (_guard, root, _outside) = setup();
        let root_text = root.to_str().unwrap();
        // Defaults when `enabled` is absent: no shell.exec.
        let defaults =
            CapabilityPolicy::from_json(&serde_json::json!({ "roots": [root_text] })).unwrap();
        assert!(defaults.allows(Capability::SessionChat));
        assert!(!defaults.allows(Capability::ShellExec));
        // Explicit list replaces the defaults entirely.
        let only_shell = CapabilityPolicy::from_json(
            &serde_json::json!({ "roots": [root_text], "enabled": ["shell.exec"] }),
        )
        .unwrap();
        assert!(only_shell.allows(Capability::ShellExec));
        assert!(!only_shell.allows(Capability::SessionChat));
        // Anything unexpected is refused, not ignored.
        for bad in [
            serde_json::json!("not an object"),
            serde_json::json!({ "enabled": ["fs.browse"] }),
            serde_json::json!({ "roots": [root_text], "extra": 1 }),
            serde_json::json!({ "roots": [root_text], "enabled": ["fs.delete"] }),
            serde_json::json!({ "roots": [root_text], "enabled": "fs.browse" }),
            serde_json::json!({ "roots": [42] }),
            serde_json::json!({ "roots": ["relative/dir"] }),
        ] {
            assert!(CapabilityPolicy::from_json(&bad).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn capability_names_round_trip_and_summary_lists_enabled_only() {
        for capability in Capability::ALL {
            assert_eq!(Capability::parse(capability.as_str()), Some(capability));
        }
        assert_eq!(Capability::parse("shell"), None);
        let (_guard, root, _outside) = setup();
        let p = policy(&root);
        assert_eq!(
            p.enabled_names(),
            vec![
                "fs.browse",
                "project.create",
                "session.create",
                "session.chat"
            ]
        );
    }

    #[test]
    fn nested_parent_traversal_dangling_children_and_multi_root_edges_fail_closed() {
        let (dir, root, outside) = setup();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root2 = base.join("root2");
        fs::create_dir(&root2).unwrap();
        let p = CapabilityPolicy::with_defaults(&[root.clone(), root2.clone()]).unwrap();

        // Even when `..` stays inside the root, parent traversal is always refused.
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, &root.join("a/../b")),
            Err(PolicyError::ParentTraversal)
        );
        assert_eq!(
            p.authorize_path(Capability::FsBrowse, Path::new("../outside")),
            Err(PolicyError::NotAbsolute)
        );

        // A child under a dangling symlink is unresolvable, not creatable.
        std::os::unix::fs::symlink(outside.join("missing"), root.join("dangling")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &root.join("dangling/child")),
            Err(PolicyError::Unresolvable)
        );

        // Symlink to another authorized root is allowed; symlink outside all roots is refused.
        std::os::unix::fs::symlink(&root2, root.join("to_root2")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &root.join("to_root2/new"))
                .unwrap(),
            root2.join("new")
        );
        std::os::unix::fs::symlink(&outside, root.join("to_outside")).unwrap();
        assert_eq!(
            p.authorize_path(Capability::ProjectCreate, &root.join("to_outside/new")),
            Err(PolicyError::OutsideRoots)
        );

        // A symlink root pointing to `/` is rejected.
        let slash_link = base.join("slash_link");
        std::os::unix::fs::symlink(Path::new("/"), &slash_link).unwrap();
        assert_eq!(
            CapabilityPolicy::with_defaults(&[slash_link]).unwrap_err(),
            PolicyError::BadRoot
        );
    }

    #[test]
    fn save_and_load_round_trip_enforces_0600_and_rejects_unsafe_files() {
        use std::os::unix::fs::PermissionsExt;
        let (_guard, root, outside) = setup();
        let nested_dir = outside.join("nested/conf");
        let policy_path = nested_dir.join("node-policy.json");

        let mut policy = CapabilityPolicy::with_defaults(&[]).unwrap();
        assert_eq!(policy.allow_root(&root).unwrap(), root);
        // Deduplicated on second allow.
        assert_eq!(policy.allow_root(&root).unwrap(), root);
        assert_eq!(policy.roots(), std::slice::from_ref(&root));

        policy.enable(Capability::ShellExec);
        assert!(policy.allows(Capability::ShellExec));
        policy.disable(Capability::ShellExec);
        assert!(!policy.allows(Capability::ShellExec));

        policy.save_to_file(&policy_path).unwrap();
        assert_eq!(
            fs::metadata(&nested_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&policy_path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let loaded = CapabilityPolicy::load_from_file(&policy_path).unwrap();
        assert_eq!(loaded.roots(), &[root.clone()]);
        assert_eq!(loaded.to_json(), policy.to_json());

        let mut mutable = loaded;
        assert!(mutable.revoke_root(&root).unwrap());
        assert!(!mutable.revoke_root(&root).unwrap());
        assert!(mutable.roots().is_empty());

        // Relative paths fail closed.
        assert_eq!(
            CapabilityPolicy::load_from_file(Path::new("rel.json")).unwrap_err(),
            PolicyError::NotAbsolute
        );
        assert_eq!(
            mutable.save_to_file(Path::new("rel.json")).unwrap_err(),
            PolicyError::NotAbsolute
        );

        // Symlink policy file and loose permissions are refused.
        let link = outside.join("link-policy.json");
        std::os::unix::fs::symlink(&policy_path, &link).unwrap();
        assert_eq!(
            CapabilityPolicy::load_from_file(&link).unwrap_err(),
            PolicyError::BadConfig
        );
        fs::set_permissions(&policy_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            CapabilityPolicy::load_from_file(&policy_path).unwrap_err(),
            PolicyError::BadConfig
        );

        // Symlink parent dir is refused on save.
        let link_dir = outside.join("link-dir");
        std::os::unix::fs::symlink(&nested_dir, &link_dir).unwrap();
        assert_eq!(
            mutable.save_to_file(&link_dir.join("p.json")).unwrap_err(),
            PolicyError::BadConfig
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    #[test]
    fn session_create_checks_actual_windows_paths_and_authorized_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let existing = root.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let policy = CapabilityPolicy::new(&[root.clone()], [Capability::SessionCreate]).unwrap();
        assert_eq!(
            policy.authorize_path(Capability::SessionCreate, &existing).unwrap(),
            existing.canonicalize().unwrap()
        );
        assert_eq!(
            policy.authorize_path(Capability::SessionCreate, &root.join("new")).unwrap(),
            root.canonicalize().unwrap().join("new")
        );
        assert!(policy.authorize_path(Capability::SessionCreate, &outside).is_err());
        assert!(policy.authorize_path(Capability::SessionCreate, Path::new("relative")).is_err());
        assert!(policy
            .authorize_path(Capability::SessionCreate, &root.join("..").join("outside"))
            .is_err());
    }
    #[test]
    fn private_policy_round_trip_and_hardlink_rejection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let path = tmp.path().join("state").join("policy.json");
        let policy = CapabilityPolicy::with_defaults(&[root]).unwrap();
        policy.save_to_file(&path).unwrap();
        assert_eq!(
            CapabilityPolicy::load_from_file(&path).unwrap().to_json(),
            policy.to_json()
        );
        let hardlink = path.with_file_name("linked.json");
        std::fs::hard_link(&path, &hardlink).unwrap();
        assert!(CapabilityPolicy::load_from_file(&path).is_err());
        assert!(policy.save_to_file(&path).is_err());
    }
}
