//! Content-addressed blob storage for Channel files and memory bodies.
//!
//! Design: ADR-0005 (revision, items 6-8) and ADR-0014. Metadata (who may read,
//! versions, retention, reference counts) lives in the database and is the
//! authority; this layer stores immutable bytes only.
//!
//! * A blob is addressed by the SHA-256 of its content, inside a (tenant, channel)
//!   scope. The same bytes in two scopes are two separate objects, so one tenant
//!   can never address another tenant's object by guessing an id.
//! * Directory names are digests of the opaque tenant and channel ids, so no
//!   caller-supplied string ever becomes a path component.
//! * Reads re-hash the bytes and fail with [`BlobError::Corrupt`] on mismatch.
//! * `delete` removes the object in one scope only. Because identical content is
//!   stored once, the caller must not delete a blob while another metadata row in
//!   the same scope still references it; orphaned objects are reclaimed by a
//!   periodic sweep (ADR-0005 item 8), never by guessing here.
//!
//! [`LocalDirBlobStore`] is the single-machine and single-node implementation.
//! An S3-compatible implementation for hosted deployments implements the same
//! trait; it is intentionally not part of this change.

use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Default per-object size cap (64 MiB). Hosted plans may pass a different limit.
pub const DEFAULT_MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum BlobError {
    #[error("invalid blob scope or id")]
    Invalid,
    #[error("blob exceeds the size limit")]
    TooLarge,
    #[error("blob not found")]
    NotFound,
    #[error("stored blob does not match its content address")]
    Corrupt,
    #[error("blob storage root is not a private directory")]
    BadRoot,
    #[error("blob storage I/O failed: {0}")]
    Io(#[source] std::io::Error),
}

fn io_error(error: std::io::Error) -> BlobError {
    if error.kind() == std::io::ErrorKind::NotFound {
        BlobError::NotFound
    } else {
        BlobError::Io(error)
    }
}

fn digest_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// The (tenant, channel) an object belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobScope {
    tenant_dir: String,
    channel_dir: String,
}

impl BlobScope {
    /// Both ids are opaque, non-empty and at most 256 bytes.
    pub fn new(tenant_id: &str, channel_id: &str) -> Result<Self, BlobError> {
        let ok = |id: &str| !id.is_empty() && id.len() <= 256;
        if !ok(tenant_id) || !ok(channel_id) {
            return Err(BlobError::Invalid);
        }
        Ok(Self {
            tenant_dir: digest_hex(tenant_id.as_bytes()),
            channel_dir: digest_hex(channel_id.as_bytes()),
        })
    }

    pub fn tenant_dir(&self) -> &str {
        &self.tenant_dir
    }

    pub fn channel_dir(&self) -> &str {
        &self.channel_dir
    }
}

/// Lowercase hex SHA-256 of the content.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobId(String);

impl BlobId {
    pub fn of(bytes: &[u8]) -> Self {
        Self(digest_hex(bytes))
    }
    pub fn parse(text: &str) -> Result<Self, BlobError> {
        if text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(text.to_owned()))
        } else {
            Err(BlobError::Invalid)
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobRef {
    pub id: BlobId,
    pub size: u64,
}

pub trait BlobStore: Send + Sync {
    /// Idempotent: storing the same bytes in the same scope returns the same id.
    fn put(&self, scope: &BlobScope, bytes: &[u8]) -> Result<BlobRef, BlobError>;
    fn get(&self, scope: &BlobScope, id: &BlobId) -> Result<Vec<u8>, BlobError>;
    fn exists(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError>;
    /// Returns whether an object was removed.
    fn delete(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError>;
    /// List all valid content-addressed blobs currently stored in `scope` for orphan GC.
    fn list_scope(&self, scope: &BlobScope) -> Result<Vec<BlobId>, BlobError>;
}

/// Objects under a private directory: `<root>/<tenant digest>/<channel digest>/<id[..2]>/<id>`.
pub struct LocalDirBlobStore {
    root: PathBuf,
    max_bytes: u64,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl LocalDirBlobStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, BlobError> {
        Self::open_with_limit(root, DEFAULT_MAX_BLOB_BYTES)
    }

    /// `root` must be absolute. An existing root must be a real directory (not a
    /// symlink) without group or other access; a missing root is created 0700.
    pub fn open_with_limit(root: impl AsRef<Path>, max_bytes: u64) -> Result<Self, BlobError> {
        let root = root.as_ref();
        if !root.is_absolute() || max_bytes == 0 {
            return Err(BlobError::BadRoot);
        }
        #[cfg(unix)]
        match fs::symlink_metadata(root) {
            Ok(meta) => {
                if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
                    return Err(BlobError::BadRoot);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(root)
                    .map_err(BlobError::Io)?;
            }
            Err(error) => return Err(BlobError::Io(error)),
        }
        #[cfg(windows)]
        pharos_platform::create_private_dir(root).map_err(|error| {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                BlobError::BadRoot
            } else {
                BlobError::Io(error)
            }
        })?;
        Ok(Self {
            root: root.to_owned(),
            max_bytes,
        })
    }

    fn dir_for(&self, scope: &BlobScope, id: &BlobId) -> PathBuf {
        self.root
            .join(&scope.tenant_dir)
            .join(&scope.channel_dir)
            .join(&id.as_str()[..2])
    }

    fn path_for(&self, scope: &BlobScope, id: &BlobId) -> PathBuf {
        self.dir_for(scope, id).join(id.as_str())
    }
}

impl BlobStore for LocalDirBlobStore {
    fn put(&self, scope: &BlobScope, bytes: &[u8]) -> Result<BlobRef, BlobError> {
        if bytes.len() as u64 > self.max_bytes {
            return Err(BlobError::TooLarge);
        }
        let id = BlobId::of(bytes);
        let dir = self.dir_for(scope, &id);
        #[cfg(unix)]
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(BlobError::Io)?;
        #[cfg(windows)]
        pharos_platform::create_private_dir(&dir).map_err(BlobError::Io)?;
        let target = dir.join(id.as_str());
        if let Ok(meta) = fs::symlink_metadata(&target) {
            // Rename is atomic, so an existing target is normally complete. Trust
            // it only if its content really hashes to this id; otherwise fall
            // through and atomically replace it, repairing a tampered object.
            if meta.is_file() && meta.len() == bytes.len() as u64 {
                #[cfg(unix)]
                let existing = fs::read(&target);
                #[cfg(windows)]
                let existing = pharos_platform::open_private_file(&target).and_then(|mut file| {
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes)?;
                    Ok(bytes)
                });
                if let Ok(existing) = existing {
                    if BlobId::of(&existing) == id {
                        return Ok(BlobRef {
                            id,
                            size: meta.len(),
                        });
                    }
                }
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp = dir.join(format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            nanos,
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)?;
            #[cfg(windows)]
            let mut file = pharos_platform::create_private_file(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&temp, &target)?;
            #[cfg(unix)]
            File::open(&dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result.map_err(BlobError::Io)?;
        Ok(BlobRef {
            id,
            size: bytes.len() as u64,
        })
    }

    fn get(&self, scope: &BlobScope, id: &BlobId) -> Result<Vec<u8>, BlobError> {
        let path = self.path_for(scope, id);
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if !meta.is_file() {
            return Err(BlobError::Corrupt);
        }
        if meta.len() > self.max_bytes {
            return Err(BlobError::TooLarge);
        }
        #[cfg(unix)]
        let file = File::open(&path).map_err(io_error)?;
        #[cfg(windows)]
        let file = pharos_platform::open_private_file(&path).map_err(io_error)?;
        let mut buffer = Vec::with_capacity(meta.len() as usize);
        file.take(self.max_bytes + 1)
            .read_to_end(&mut buffer)
            .map_err(BlobError::Io)?;
        if BlobId::of(&buffer) != *id {
            return Err(BlobError::Corrupt);
        }
        Ok(buffer)
    }

    fn exists(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError> {
        match fs::symlink_metadata(self.path_for(scope, id)) {
            Ok(meta) => Ok(meta.is_file()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(BlobError::Io(error)),
        }
    }

    fn delete(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError> {
        match fs::remove_file(self.path_for(scope, id)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(BlobError::Io(error)),
        }
    }

    fn list_scope(&self, scope: &BlobScope) -> Result<Vec<BlobId>, BlobError> {
        let scope_dir = self.root.join(&scope.tenant_dir).join(&scope.channel_dir);
        let scope_meta = match fs::symlink_metadata(&scope_dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(BlobError::Io(error)),
        };
        if !scope_meta.is_dir() {
            return Ok(Vec::new());
        }
        let mut ids = Vec::new();
        for shard_entry in fs::read_dir(&scope_dir).map_err(BlobError::Io)? {
            let shard_entry = shard_entry.map_err(BlobError::Io)?;
            let shard_name = shard_entry.file_name();
            let Some(shard) = shard_name.to_str() else {
                continue;
            };
            if shard.len() != 2
                || !shard
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                continue;
            }
            let shard_path = shard_entry.path();
            let Ok(shard_meta) = fs::symlink_metadata(&shard_path) else {
                continue;
            };
            if !shard_meta.is_dir() {
                continue;
            }
            for item_entry in fs::read_dir(&shard_path).map_err(BlobError::Io)? {
                let item_entry = item_entry.map_err(BlobError::Io)?;
                let item_name = item_entry.file_name();
                let Some(item_str) = item_name.to_str() else {
                    continue;
                };
                if !item_str.starts_with(shard) {
                    continue;
                }
                let Ok(id) = BlobId::parse(item_str) else {
                    continue;
                };
                let Ok(item_meta) = fs::symlink_metadata(item_entry.path()) else {
                    continue;
                };
                if !item_meta.is_file() {
                    continue;
                }
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, LocalDirBlobStore) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("blobs");
        let store = LocalDirBlobStore::open(&root).unwrap();
        (dir, store)
    }

    fn scope(tenant: &str, channel: &str) -> BlobScope {
        BlobScope::new(tenant, channel).unwrap()
    }

    #[test]
    fn round_trip_is_idempotent_and_content_addressed() {
        let (_guard, store) = store();
        let s = scope("tenant-a", "chan-1");
        let first = store.put(&s, b"hello").unwrap();
        let second = store.put(&s, b"hello").unwrap();
        assert_eq!(first, second);
        assert_eq!(first.size, 5);
        assert_eq!(first.id, BlobId::of(b"hello"));
        assert_eq!(store.get(&s, &first.id).unwrap(), b"hello");
        assert!(store.exists(&s, &first.id).unwrap());
    }

    #[test]
    fn other_tenant_or_channel_cannot_read_the_object() {
        let (_guard, store) = store();
        let a = scope("tenant-a", "chan-1");
        let r = store.put(&a, b"secret").unwrap();
        for other in [scope("tenant-b", "chan-1"), scope("tenant-a", "chan-2")] {
            assert!(matches!(store.get(&other, &r.id), Err(BlobError::NotFound)));
            assert!(!store.exists(&other, &r.id).unwrap());
            assert!(!store.delete(&other, &r.id).unwrap());
        }
        assert_eq!(store.get(&a, &r.id).unwrap(), b"secret");
    }

    #[test]
    fn tampered_content_is_detected_on_read() {
        let (_guard, store) = store();
        let s = scope("tenant-a", "chan-1");
        let r = store.put(&s, b"original").unwrap();
        fs::write(store.path_for(&s, &r.id), b"modified").unwrap();
        assert!(matches!(store.get(&s, &r.id), Err(BlobError::Corrupt)));
        // Storing the same content again repairs the tampered object.
        store.put(&s, b"original").unwrap();
        assert_eq!(store.get(&s, &r.id).unwrap(), b"original");
    }

    #[test]
    fn size_limit_applies_to_put() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalDirBlobStore::open_with_limit(dir.path().join("b"), 4).unwrap();
        let s = scope("t", "c");
        assert!(store.put(&s, b"1234").is_ok());
        assert!(matches!(store.put(&s, b"12345"), Err(BlobError::TooLarge)));
    }

    #[test]
    fn delete_removes_only_the_requested_object() {
        let (_guard, store) = store();
        let s = scope("t", "c");
        let keep = store.put(&s, b"keep").unwrap();
        let gone = store.put(&s, b"drop").unwrap();
        assert!(store.delete(&s, &gone.id).unwrap());
        assert!(!store.delete(&s, &gone.id).unwrap());
        assert!(matches!(store.get(&s, &gone.id), Err(BlobError::NotFound)));
        assert_eq!(store.get(&s, &keep.id).unwrap(), b"keep");
    }

    #[test]
    fn ids_and_scopes_reject_path_like_input() {
        assert!(BlobId::parse("../../etc/passwd").is_err());
        assert!(BlobId::parse(&"A".repeat(64)).is_err());
        assert!(BlobId::parse(&"a".repeat(63)).is_err());
        assert!(BlobId::parse(&"a".repeat(64)).is_ok());
        assert!(BlobScope::new("", "c").is_err());
        assert!(BlobScope::new("t", &"x".repeat(257)).is_err());
        // Path-like opaque ids are accepted but never become path components.
        let (_guard, store) = store();
        let s = scope("../tenant", "../../channel");
        let r = store.put(&s, b"x").unwrap();
        let path = store.path_for(&s, &r.id);
        let relative = path.strip_prefix(&store.root).unwrap();
        let parts: Vec<_> = relative.components().collect();
        // tenant digest / channel digest / id prefix / id, all plain names.
        assert_eq!(parts.len(), 4);
        assert!(parts
            .iter()
            .all(|part| matches!(part, std::path::Component::Normal(_))));
        assert!(path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn files_and_directories_use_private_windows_acl() {
        let (_guard, store) = store();
        let s = scope("t", "c");
        let r = store.put(&s, b"private").unwrap();
        pharos_platform::verify_private_dir(&store.root).unwrap();
        pharos_platform::verify_private_dir(&store.dir_for(&s, &r.id)).unwrap();
        pharos_platform::open_private_file(&store.path_for(&s, &r.id)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn files_and_directories_are_private() {
        let (_guard, store) = store();
        let s = scope("t", "c");
        let r = store.put(&s, b"private").unwrap();
        let file_mode = fs::metadata(store.path_for(&s, &r.id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(file_mode & 0o077, 0);
        let dir_mode = fs::metadata(store.dir_for(&s, &r.id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o077, 0);
    }

    #[cfg(unix)]
    #[test]
    fn root_must_be_absolute_private_and_not_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            LocalDirBlobStore::open("relative/path"),
            Err(BlobError::BadRoot)
        ));
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            LocalDirBlobStore::open(&real),
            Err(BlobError::BadRoot)
        ));
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(LocalDirBlobStore::open(&real).is_ok());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(matches!(
            LocalDirBlobStore::open(&link),
            Err(BlobError::BadRoot)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_at_blob_path_is_never_followed_and_oversized_on_disk_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("blobs");
        assert!(matches!(
            LocalDirBlobStore::open_with_limit(&root, 0),
            Err(BlobError::BadRoot)
        ));
        let store = LocalDirBlobStore::open(&root).unwrap();
        let s = scope("tenant-a", "chan-1");
        let payload = b"secret-blob";
        let id = BlobId::of(payload);
        let blob_dir = store.dir_for(&s, &id);
        fs::create_dir_all(&blob_dir).unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, b"do-not-read-or-overwrite").unwrap();
        let target = store.path_for(&s, &id);
        std::os::unix::fs::symlink(&outside, &target).unwrap();

        assert!(matches!(store.get(&s, &id), Err(BlobError::Corrupt)));
        assert!(!store.exists(&s, &id).unwrap());

        // Atomic rename replaces the symlink itself without clobbering its target.
        let put_ref = store.put(&s, payload).unwrap();
        assert_eq!(put_ref.id, id);
        assert_eq!(store.get(&s, &id).unwrap(), payload);
        assert_eq!(fs::read(&outside).unwrap(), b"do-not-read-or-overwrite");

        // Reopening with a smaller limit rejects reading an already-stored larger blob.
        let small = LocalDirBlobStore::open_with_limit(&root, 4).unwrap();
        assert!(matches!(small.get(&s, &id), Err(BlobError::TooLarge)));
    }

    #[cfg(unix)]
    #[test]
    fn list_scope_handles_missing_populated_and_ignores_symlinks_and_non_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalDirBlobStore::open(dir.path().join("blobs")).unwrap();
        let s1 = scope("tenant-a", "chan-1");
        let s2 = scope("tenant-a", "chan-2");
        assert!(store.list_scope(&s1).unwrap().is_empty());

        let r1 = store.put(&s1, b"alpha").unwrap();
        let r2 = store.put(&s1, b"beta").unwrap();
        let _other = store.put(&s2, b"gamma").unwrap();

        // Add non-blob files, temp files, wrong-shard files, and symlinks inside s1.
        let scope_dir = store.root.join(s1.tenant_dir()).join(s1.channel_dir());
        fs::write(scope_dir.join("stray-file"), b"nope").unwrap();
        let shard_dir = scope_dir.join(&r1.id.as_str()[..2]);
        fs::write(shard_dir.join(".tmp-123"), b"tmp").unwrap();
        fs::write(shard_dir.join("not-a-blob"), b"bad").unwrap();
        let outside = dir.path().join("outside");
        fs::write(&outside, b"secret").unwrap();
        let fake_id = BlobId::of(b"symlink-target");
        let fake_shard = scope_dir.join(&fake_id.as_str()[..2]);
        fs::create_dir_all(&fake_shard).unwrap();
        std::os::unix::fs::symlink(&outside, fake_shard.join(fake_id.as_str())).unwrap();

        let symlink_shard = scope_dir.join("ff");
        let target_dir = dir.path().join("real-dir");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(target_dir.join(&"f".repeat(64)), b"x").unwrap();
        std::os::unix::fs::symlink(&target_dir, &symlink_shard).unwrap();

        let listed = store.list_scope(&s1).unwrap();
        let mut expected = vec![r1.id, r2.id];
        expected.sort();
        assert_eq!(listed, expected);
    }
}
