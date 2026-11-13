//! Host-side file helpers for the right-panel surface (artifact/diff/image bytes).
//!
//! These are deliberately bounded: callers pass an explicit byte limit and get an
//! honest `truncated` flag back instead of a silently shortened blob.

use crate::sha256::Sha256;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Bytes read from a file, capped at the caller's limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeFile {
    pub bytes: Vec<u8>,
    /// True when the file is larger than the requested limit.
    pub truncated: bool,
}

/// Read at most `limit` bytes from `path`.
pub fn read_file_limited(path: &Path, limit: u64) -> io::Result<ProbeFile> {
    let mut file = File::open(path)?;
    let metadata_len = file.metadata().map(|metadata| metadata.len()).ok();
    let mut buffer = Vec::new();
    let mut remaining = limit;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if remaining == 0 {
            break;
        }
        let want = chunk.len().min(remaining as usize);
        let read = file.read(&mut chunk[..want])?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        remaining = remaining.saturating_sub(read as u64);
    }
    let truncated = match metadata_len {
        Some(len) => len > limit,
        None => remaining == 0 && !buffer.is_empty() && file.read(&mut chunk[..1])? > 0,
    };
    Ok(ProbeFile {
        bytes: buffer,
        truncated,
    })
}

/// Hex SHA-256 of a file's bytes (streamed; does not load the whole file at once).
pub fn hash_file_sha256(path: &Path) -> io::Result<String> {
    use std::fmt::Write as _;

    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
    }
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        // Writing into a `String` cannot fail.
        let _ = write!(encoded, "{byte:02x}");
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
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
    fn reads_capped_bytes_and_reports_truncation() {
        let dir = scratch_dir("read");
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let path = dir.join("notes.md");
        if fs::write(&path, b"hello world").is_err() {
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let full = read_file_limited(&path, 1024).expect("small file reads");
        assert_eq!(full.bytes, b"hello world");
        assert!(!full.truncated);

        let capped = read_file_limited(&path, 5).expect("capped read");
        assert_eq!(capped.bytes, b"hello");
        assert!(capped.truncated);

        assert!(read_file_limited(&dir.join("missing"), 16).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_hash_matches_sha256_bytes() {
        let dir = scratch_dir("hash");
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let path = dir.join("notes.md");
        if fs::write(&path, b"abc").is_err() {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        assert_eq!(
            hash_file_sha256(&path).expect("file hashes"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
