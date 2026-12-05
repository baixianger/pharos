//! Portable Channel package (ADR-0005 revision item 5).
//!
//! Lets a user move a Channel between a single machine, a self-hosted server and
//! the hosted service without a database-level migration. This module defines
//! the on-disk format and verifies it; it does not read or write any store, so
//! both backends can use it unchanged.
//!
//! Layout of a package directory:
//!
//! ```text
//! manifest.json   format name and version, counts, SHA-256 of each .jsonl file
//! threads.jsonl   one thread per line
//! messages.jsonl  one message per line
//! files.jsonl     one file (with its versions) per line
//! memory.jsonl    one memory entry per line
//! blobs/<id>      raw bytes; <id> is the lowercase hex SHA-256 of the content
//! ```
//!
//! Reading is strict and fail-closed: any hash, size, reference or name that
//! does not check out rejects the whole package, and nothing is partially
//! returned. Packages carry no secrets by design (no credentials, tokens or
//! download links); the caller decides what to put in the records.
//!
//! The hashes detect corruption and accidental edits. They do not prove who
//! made the package: anyone who can write the directory can change a section
//! and recompute its hash. Authenticity (a signature) is a later addition.
//! Directories are created 0700, but a package may be copied or unpacked with
//! looser modes, so reading does not insist on a private directory.

use crate::blob_store::{BlobId, DEFAULT_MAX_BLOB_BYTES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

pub const FORMAT: &str = "pharos-channel-package";
pub const VERSION: u32 = 1;
/// Upper bounds that keep a hostile package from exhausting memory.
const MAX_JSONL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_RECORDS: usize = 1_000_000;
/// Total blob bytes a single package may hold, so exporting cannot exhaust memory.
const MAX_TOTAL_BLOB_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_VERSIONS_PER_FILE: usize = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("package directory is missing, not private, or not empty when creating")]
    BadDirectory,
    #[error("unsupported package format or version")]
    Unsupported,
    #[error("package content failed verification: {0}")]
    Invalid(&'static str),
    #[error("package I/O failed: {0}")]
    Io(#[source] std::io::Error),
}

impl From<std::io::Error> for PackageError {
    fn from(error: std::io::Error) -> Self {
        PackageError::Io(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadRecord {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageRecord {
    pub id: String,
    pub thread_id: Option<String>,
    pub author: String,
    pub text: String,
    pub ts_ms: i64,
    #[serde(default)]
    pub target_member_ids: Vec<String>,
    #[serde(default)]
    pub file_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileVersion {
    pub version: u32,
    /// Blob id: lowercase hex SHA-256 of the content.
    pub blob: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRecord {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub versions: Vec<FileVersion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRecord {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub source_message_ids: Vec<String>,
    pub created_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ChannelPackage {
    pub channel_id: String,
    pub channel_name: String,
    pub threads: Vec<ThreadRecord>,
    pub messages: Vec<MessageRecord>,
    pub files: Vec<FileRecord>,
    pub memory: Vec<MemoryRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u32,
    created_ms: i64,
    channel_id: String,
    channel_name: String,
    /// section file name -> (record count, SHA-256 hex of the whole file)
    sections: BTreeMap<String, SectionInfo>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionInfo {
    records: usize,
    sha256: String,
}

const SECTIONS: [&str; 4] = [
    "threads.jsonl",
    "messages.jsonl",
    "files.jsonl",
    "memory.jsonl",
];

fn plain_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn hex_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn lines<T: Serialize>(records: &[T]) -> Result<Vec<u8>, PackageError> {
    let mut out = Vec::new();
    for record in records {
        serde_json::to_writer(&mut out, record)
            .map_err(|_| PackageError::Invalid("record not serializable"))?;
        out.push(b'\n');
    }
    Ok(out)
}

/// The structural checks shared by writing and reading: ids, references and
/// versions. File bytes are checked separately against the blobs.
fn check_structure(package: &ChannelPackage) -> Result<(), PackageError> {
    if package.threads.len() > MAX_RECORDS
        || package.messages.len() > MAX_RECORDS
        || package.files.len() > MAX_RECORDS
        || package.memory.len() > MAX_RECORDS
        || package.files.iter().any(|f| f.versions.len() > MAX_VERSIONS_PER_FILE)
    {
        return Err(PackageError::Invalid("too many records"));
    }
    if !plain_id(&package.channel_id) || package.channel_name.len() > 1024 {
        return Err(PackageError::Invalid("channel identity"));
    }
    let mut threads = BTreeSet::new();
    for thread in &package.threads {
        if !plain_id(&thread.id) || !threads.insert(thread.id.as_str()) {
            return Err(PackageError::Invalid("thread id"));
        }
    }
    let mut files = BTreeSet::new();
    for file in &package.files {
        if !plain_id(&file.id)
            || !files.insert(file.id.as_str())
            || file.name.is_empty()
            || file.name.len() > 255
            || file.name.contains(['/', '\\', '\0'])
            || file.name == "."
            || file.name == ".."
            || file.versions.is_empty()
        {
            return Err(PackageError::Invalid("file record"));
        }
        let mut seen = BTreeSet::new();
        for version in &file.versions {
            if version.version == 0
                || !seen.insert(version.version)
                || version.size > DEFAULT_MAX_BLOB_BYTES
                || BlobId::parse(&version.blob).is_err()
            {
                return Err(PackageError::Invalid("file version"));
            }
        }
    }
    let mut messages = BTreeSet::new();
    for message in &package.messages {
        if !plain_id(&message.id)
            || !messages.insert(message.id.as_str())
            || !plain_id(&message.author)
            || message
                .thread_id
                .as_deref()
                .is_some_and(|thread| !threads.contains(thread))
            || message.file_ids.iter().any(|id| !files.contains(id.as_str()))
        {
            return Err(PackageError::Invalid("message record"));
        }
    }
    let mut memory = BTreeSet::new();
    for entry in &package.memory {
        if !plain_id(&entry.id)
            || !memory.insert(entry.id.as_str())
            || entry
                .source_message_ids
                .iter()
                .any(|id| !messages.contains(id.as_str()))
        {
            return Err(PackageError::Invalid("memory record"));
        }
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), PackageError> {
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    #[cfg(windows)]
    let mut file = pharos_platform::create_private_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn create_package_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(windows)]
fn create_package_dir(dir: &Path) -> std::io::Result<()> {
    pharos_platform::create_new_private_dir(dir)
}

#[cfg(unix)]
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(windows)]
fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    // Individual files are flushed, but directory-entry durability is not
    // guaranteed: std has no Windows equivalent of Unix directory fsync.
    Ok(())
}

/// Write `package` into a new private directory `dir` (must not exist).
/// On Windows the parent must already have a private ACL; otherwise returns
/// `BadDirectory`. Unix creates the directory with mode 0700.
/// `blob` returns the bytes for a blob id; each is re-hashed before it is
/// written, so a wrong or tampered source can never produce a package that
/// fails verification later.
pub fn write_package(
    dir: &Path,
    package: &ChannelPackage,
    created_ms: i64,
    blob: &mut dyn FnMut(&str) -> Result<Vec<u8>, PackageError>,
) -> Result<(), PackageError> {
    if !dir.is_absolute() || fs::symlink_metadata(dir).is_ok() {
        return Err(PackageError::BadDirectory);
    }
    #[cfg(windows)]
    {
        let parent = dir.parent().ok_or(PackageError::BadDirectory)?;
        pharos_platform::verify_private_dir(parent).map_err(|_| PackageError::BadDirectory)?;
    }
    check_structure(package)?;
    // Gather every blob first so a failure leaves nothing on disk.
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total: u64 = 0;
    for file in &package.files {
        for version in &file.versions {
            if blobs.contains_key(&version.blob) {
                continue;
            }
            total = total.saturating_add(version.size);
            if total > MAX_TOTAL_BLOB_BYTES {
                return Err(PackageError::Invalid("package would exceed the size limit"));
            }
            let bytes = blob(&version.blob)?;
            if bytes.len() as u64 != version.size || BlobId::of(&bytes).as_str() != version.blob {
                return Err(PackageError::Invalid("blob does not match its record"));
            }
            blobs.insert(version.blob.clone(), bytes);
        }
    }
    let sections: [(&str, Vec<u8>, usize); 4] = [
        ("threads.jsonl", lines(&package.threads)?, package.threads.len()),
        ("messages.jsonl", lines(&package.messages)?, package.messages.len()),
        ("files.jsonl", lines(&package.files)?, package.files.len()),
        ("memory.jsonl", lines(&package.memory)?, package.memory.len()),
    ];
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        version: VERSION,
        created_ms,
        channel_id: package.channel_id.clone(),
        channel_name: package.channel_name.clone(),
        sections: sections
            .iter()
            .map(|(name, bytes, records)| {
                (
                    (*name).to_owned(),
                    SectionInfo {
                        records: *records,
                        sha256: hex_digest(bytes),
                    },
                )
            })
            .collect(),
    };
    // A package that `read_package` could not read is never worth keeping.
    if sections.iter().any(|(_, bytes, _)| bytes.len() as u64 > MAX_JSONL_BYTES) {
        return Err(PackageError::Invalid("section too large"));
    }
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| PackageError::Invalid("manifest not serializable"))?;
    create_package_dir(dir)?;
    let written = (|| -> Result<(), PackageError> {
        let blob_dir = dir.join("blobs");
        create_package_dir(&blob_dir)?;
        for (name, bytes, _) in &sections {
            write_private(&dir.join(name), bytes)?;
        }
        for (id, bytes) in &blobs {
            write_private(&blob_dir.join(id), bytes)?;
        }
        sync_directory(&blob_dir)?;
        // The manifest goes last: its presence marks a complete package.
        write_private(&dir.join("manifest.json"), &manifest_bytes)?;
        sync_directory(dir)?;
        Ok(())
    })();
    if written.is_err() {
        // We created `dir` a moment ago, so removing it cannot touch other data.
        let _ = fs::remove_dir_all(dir);
    }
    written
}

fn is_plain_dir(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    if meta.file_attributes() & 0x400 != 0 { // FILE_ATTRIBUTE_REPARSE_POINT
        return false;
    }
    meta.is_dir()
}

/// Open a regular file without following a symlink swapped in after the check:
/// Unix compares handle identity; Windows opens the reparse point itself and
/// rejects it. Package checksums verify the content read from the handle.
fn read_regular(path: &Path, limit: u64) -> Result<Vec<u8>, PackageError> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.len() > limit {
        return Err(PackageError::Invalid("not a regular file or too large"));
    }
    #[cfg(unix)]
    let file = File::open(path)?;
    #[cfg(windows)]
    let file = OpenOptions::new()
        .read(true)
        // FILE_FLAG_OPEN_REPARSE_POINT: inspect the object, never its target.
        .custom_flags(0x0020_0000)
        .open(path)?;
    let opened = file.metadata()?;
    #[cfg(unix)]
    let changed = opened.dev() != before.dev() || opened.ino() != before.ino();
    #[cfg(windows)]
    let changed = opened.file_attributes() & 0x400 != 0; // FILE_ATTRIBUTE_REPARSE_POINT
    if !opened.is_file() || changed {
        return Err(PackageError::Invalid("file changed while reading"));
    }
    let mut bytes = Vec::with_capacity(opened.len().min(limit) as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(PackageError::Invalid("file grew beyond the limit"));
    }
    Ok(bytes)
}

fn parse_lines<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
    info: &SectionInfo,
) -> Result<Vec<T>, PackageError> {
    if hex_digest(bytes) != info.sha256 {
        return Err(PackageError::Invalid("section hash mismatch"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| PackageError::Invalid("not UTF-8"))?;
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= MAX_RECORDS {
            return Err(PackageError::Invalid("too many records"));
        }
        out.push(serde_json::from_str(line).map_err(|_| PackageError::Invalid("bad record"))?);
    }
    if out.len() != info.records {
        return Err(PackageError::Invalid("record count mismatch"));
    }
    Ok(out)
}

/// Read and fully verify a package directory. Every referenced blob must exist,
/// match its size and content address, and nothing unreferenced may sit in
/// `blobs/`. Returns the records; use [`read_blob`] to fetch file bytes.
pub fn read_package(dir: &Path) -> Result<ChannelPackage, PackageError> {
    if !dir.is_absolute() {
        return Err(PackageError::BadDirectory);
    }
    // A symlink is refused; a copied or unpacked package may have any mode.
    let meta = fs::symlink_metadata(dir).map_err(|_| PackageError::BadDirectory)?;
    if !is_plain_dir(&meta) {
        return Err(PackageError::BadDirectory);
    }
    let manifest: Manifest = serde_json::from_slice(&read_regular(&dir.join("manifest.json"), 1 << 20)?)
        .map_err(|_| PackageError::Invalid("manifest"))?;
    if manifest.format != FORMAT || manifest.version != VERSION {
        return Err(PackageError::Unsupported);
    }
    if manifest.sections.keys().map(String::as_str).collect::<Vec<_>>()
        != SECTIONS.iter().copied().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>()
    {
        return Err(PackageError::Invalid("manifest sections"));
    }
    let section = |name: &str| -> Result<Vec<u8>, PackageError> {
        read_regular(&dir.join(name), MAX_JSONL_BYTES)
    };
    let package = ChannelPackage {
        channel_id: manifest.channel_id.clone(),
        channel_name: manifest.channel_name.clone(),
        threads: parse_lines(&section("threads.jsonl")?, &manifest.sections["threads.jsonl"])?,
        messages: parse_lines(&section("messages.jsonl")?, &manifest.sections["messages.jsonl"])?,
        files: parse_lines(&section("files.jsonl")?, &manifest.sections["files.jsonl"])?,
        memory: parse_lines(&section("memory.jsonl")?, &manifest.sections["memory.jsonl"])?,
    };
    check_structure(&package)?;
    // Verify the blob set exactly: every referenced blob, no extras.
    let mut expected: BTreeMap<&str, u64> = BTreeMap::new();
    for file in &package.files {
        for version in &file.versions {
            if expected.insert(&version.blob, version.size).is_some_and(|s| s != version.size) {
                return Err(PackageError::Invalid("conflicting blob sizes"));
            }
        }
    }
    let blob_dir = dir.join("blobs");
    let blob_meta = fs::symlink_metadata(&blob_dir).map_err(|_| PackageError::Invalid("blobs"))?;
    if !is_plain_dir(&blob_meta) {
        return Err(PackageError::Invalid("blobs"));
    }
    let mut present = BTreeSet::new();
    for entry in fs::read_dir(&blob_dir)? {
        let name = entry?.file_name();
        let name = name.to_str().ok_or(PackageError::Invalid("blob name"))?;
        present.insert(name.to_owned());
        if present.len() > expected.len() {
            // More entries than records reference: stop before listing a huge directory.
            return Err(PackageError::Invalid("blob set differs from file records"));
        }
    }
    if present != expected.keys().map(|k| (*k).to_owned()).collect::<BTreeSet<_>>() {
        return Err(PackageError::Invalid("blob set differs from file records"));
    }
    for (id, size) in &expected {
        let bytes = read_regular(&blob_dir.join(id), DEFAULT_MAX_BLOB_BYTES)?;
        if bytes.len() as u64 != *size || BlobId::of(&bytes).as_str() != *id {
            return Err(PackageError::Invalid("blob does not match its record"));
        }
    }
    Ok(package)
}

/// Bytes of one blob of a package that [`read_package`] already verified.
pub fn read_blob(dir: &Path, id: &str) -> Result<Vec<u8>, PackageError> {
    let id = BlobId::parse(id).map_err(|_| PackageError::Invalid("blob id"))?;
    if !is_plain_dir(&fs::symlink_metadata(dir.join("blobs"))?) {
        return Err(PackageError::Invalid("blobs"));
    }
    let bytes = read_regular(&dir.join("blobs").join(id.as_str()), DEFAULT_MAX_BLOB_BYTES)?;
    if BlobId::of(&bytes) != id {
        return Err(PackageError::Invalid("blob does not match its id"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    const NOW: i64 = 1_800_000_000_000;

    fn sample() -> (ChannelPackage, BTreeMap<String, Vec<u8>>) {
        let pdf = b"%PDF-1.7 pretend".to_vec();
        let png = b"pretend png".to_vec();
        let (pdf_id, png_id) = (BlobId::of(&pdf), BlobId::of(&png));
        let package = ChannelPackage {
            channel_id: "chan-1".into(),
            channel_name: "General".into(),
            threads: vec![ThreadRecord {
                id: "t1".into(),
                title: "Plan".into(),
            }],
            messages: vec![
                MessageRecord {
                    id: "m1".into(),
                    thread_id: Some("t1".into()),
                    author: "alice".into(),
                    text: "see the file".into(),
                    ts_ms: NOW,
                    target_member_ids: vec!["bob".into()],
                    file_ids: vec!["f1".into()],
                },
                MessageRecord {
                    id: "m2".into(),
                    thread_id: None,
                    author: "bob".into(),
                    text: "ok".into(),
                    ts_ms: NOW + 1,
                    target_member_ids: vec![],
                    file_ids: vec![],
                },
            ],
            files: vec![FileRecord {
                id: "f1".into(),
                name: "spec.pdf".into(),
                content_type: "application/pdf".into(),
                versions: vec![
                    FileVersion {
                        version: 1,
                        blob: pdf_id.as_str().into(),
                        size: pdf.len() as u64,
                    },
                    FileVersion {
                        version: 2,
                        blob: png_id.as_str().into(),
                        size: png.len() as u64,
                    },
                ],
            }],
            memory: vec![MemoryRecord {
                id: "mem1".into(),
                text: "the spec is the source of truth".into(),
                source_message_ids: vec!["m1".into()],
                created_ms: NOW + 2,
            }],
        };
        let mut blobs = BTreeMap::new();
        blobs.insert(pdf_id.as_str().to_owned(), pdf);
        blobs.insert(png_id.as_str().to_owned(), png);
        (package, blobs)
    }

    fn export(dir: &Path, package: &ChannelPackage, blobs: &BTreeMap<String, Vec<u8>>) {
        write_package(dir, package, NOW, &mut |id| {
            blobs
                .get(id)
                .cloned()
                .ok_or(PackageError::Invalid("missing blob"))
        })
        .unwrap();
    }

    fn private_test_base(guard: &tempfile::TempDir) -> std::path::PathBuf {
        let base = fs::canonicalize(guard.path()).unwrap();
        #[cfg(windows)]
        {
            let base = base.join("private");
            pharos_platform::create_private_dir(&base).unwrap();
            base
        }
        #[cfg(unix)]
        { base }
    }

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, ChannelPackage, BTreeMap<String, Vec<u8>>) {
        let guard = tempfile::tempdir().unwrap();
        let base = private_test_base(&guard);
        let dir = base.join("pkg");
        let (package, blobs) = sample();
        export(&dir, &package, &blobs);
        (guard, dir, package, blobs)
    }

    #[test]
    fn round_trip_preserves_every_record_and_blob() {
        let (_guard, dir, package, blobs) = fixture();
        let read = read_package(&dir).unwrap();
        assert_eq!(read, package);
        for (id, bytes) in &blobs {
            assert_eq!(&read_blob(&dir, id).unwrap(), bytes);
        }
    }

    #[cfg(unix)]
    #[test]
    fn package_files_are_private() {
        let (_guard, dir, _package, _blobs) = fixture();
        for entry in ["", "manifest.json", "messages.jsonl", "blobs"] {
            let mode = fs::metadata(dir.join(entry)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{entry} is not private");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_export_creates_private_files_and_directories() {
        let (_guard, dir, package, _) = fixture();
        pharos_platform::verify_private_dir(&dir).unwrap();
        pharos_platform::verify_private_dir(&dir.join("blobs")).unwrap();
        pharos_platform::open_private_file(&dir.join("manifest.json")).unwrap();
        assert_eq!(read_package(&dir).unwrap(), package);
    }

    #[test]
    fn tampering_with_any_section_blob_or_manifest_is_rejected() {
        let (_guard, dir, _package, blobs) = fixture();
        // Section edited.
        let messages = dir.join("messages.jsonl");
        let original = fs::read(&messages).unwrap();
        let mut edited = original.clone();
        edited.extend_from_slice(b"\n");
        fs::write(&messages, &edited).unwrap();
        assert!(read_package(&dir).is_err());
        fs::write(&messages, &original).unwrap();
        assert!(read_package(&dir).is_ok());
        // Blob content edited (same size).
        let id = blobs.keys().next().unwrap();
        let path = dir.join("blobs").join(id);
        let blob_original = fs::read(&path).unwrap();
        let mut blob_edited = blob_original.clone();
        blob_edited[0] ^= 1;
        fs::write(&path, &blob_edited).unwrap();
        assert!(read_package(&dir).is_err());
        assert!(read_blob(&dir, id).is_err());
        fs::write(&path, &blob_original).unwrap();
        // An extra, unreferenced blob.
        fs::write(dir.join("blobs").join("a".repeat(64)), b"stray").unwrap();
        assert!(read_package(&dir).is_err());
        fs::remove_file(dir.join("blobs").join("a".repeat(64))).unwrap();
        // Unsupported version.
        let manifest = dir.join("manifest.json");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("\"version\": 1", "\"version\": 2")).unwrap();
        assert!(matches!(read_package(&dir), Err(PackageError::Unsupported)));
    }

    #[test]
    fn dangling_references_are_rejected_at_write_time() {
        let guard = tempfile::tempdir().unwrap();
        let base = private_test_base(&guard);
        let (mut package, blobs) = sample();
        package.messages[0].file_ids = vec!["nope".into()];
        let result = write_package(&base.join("a"), &package, NOW, &mut |id| {
            Ok(blobs[id].clone())
        });
        assert!(matches!(result, Err(PackageError::Invalid(_))));
        let (mut package, blobs) = sample();
        package.messages[0].thread_id = Some("ghost".into());
        let result = write_package(&base.join("b"), &package, NOW, &mut |id| {
            Ok(blobs[id].clone())
        });
        assert!(matches!(result, Err(PackageError::Invalid(_))));
        let (mut package, blobs) = sample();
        package.memory[0].source_message_ids = vec!["ghost".into()];
        let result = write_package(&base.join("c"), &package, NOW, &mut |id| {
            Ok(blobs[id].clone())
        });
        assert!(matches!(result, Err(PackageError::Invalid(_))));
        // Nothing was left behind by the failed writes.
        assert!(fs::symlink_metadata(base.join("a")).is_err());
    }

    #[test]
    fn a_blob_source_that_returns_wrong_bytes_is_refused() {
        let guard = tempfile::tempdir().unwrap();
        let base = private_test_base(&guard);
        let (package, _blobs) = sample();
        let result = write_package(&base.join("pkg"), &package, NOW, &mut |_| {
            Ok(b"not the right bytes".to_vec())
        });
        assert!(matches!(result, Err(PackageError::Invalid(_))));
        assert!(fs::symlink_metadata(base.join("pkg")).is_err());
    }

    #[test]
    fn unsafe_names_ids_and_destinations_are_refused() {
        let guard = tempfile::tempdir().unwrap();
        let base = private_test_base(&guard);
        for bad_name in ["../escape.pdf", "a/b.pdf", "..", ""] {
            let (mut package, blobs) = sample();
            package.files[0].name = bad_name.into();
            assert!(write_package(&base.join("p"), &package, NOW, &mut |id| Ok(blobs[id].clone())).is_err());
        }
        let (mut package, blobs) = sample();
        package.threads.push(ThreadRecord {
            id: "t1".into(),
            title: "duplicate id".into(),
        });
        assert!(write_package(&base.join("p"), &package, NOW, &mut |id| Ok(blobs[id].clone())).is_err());
        // An existing destination and a relative one are both refused.
        let (package, blobs) = sample();
        fs::create_dir(base.join("exists")).unwrap();
        assert!(matches!(
            write_package(&base.join("exists"), &package, NOW, &mut |id| Ok(blobs[id].clone())),
            Err(PackageError::BadDirectory)
        ));
        assert!(matches!(
            write_package(Path::new("relative/pkg"), &package, NOW, &mut |id| Ok(blobs[id].clone())),
            Err(PackageError::BadDirectory)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directories_are_refused_but_copied_modes_are_fine() {
        let (_guard, dir, package, _blobs) = fixture();
        let link = dir.parent().unwrap().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(matches!(read_package(&link), Err(PackageError::BadDirectory)));
        // A package that was copied or unpacked with looser modes still reads.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(read_package(&dir).unwrap(), package);
    }

    #[cfg(unix)]
    #[test]
    fn a_blob_replaced_by_a_symlink_is_refused() {
        let (_guard, dir, _package, blobs) = fixture();
        let id = blobs.keys().next().unwrap();
        let path = dir.join("blobs").join(id);
        let bytes = fs::read(&path).unwrap();
        let outside = dir.parent().unwrap().join("outside-copy");
        fs::write(&outside, &bytes).unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        // Same bytes behind a symlink must still be refused, not followed.
        assert!(read_package(&dir).is_err());
        assert!(read_blob(&dir, id).is_err());
    }

    #[test]
    fn records_reject_unknown_fields() {
        // Checked directly: a package edit would be caught by the section hash
        // before it ever reached deserialization.
        assert!(serde_json::from_str::<ThreadRecord>(r#"{"id":"t","title":"x"}"#).is_ok());
        assert!(
            serde_json::from_str::<ThreadRecord>(r#"{"id":"t","title":"x","extra":1}"#).is_err()
        );
        assert!(serde_json::from_str::<MessageRecord>(
            r#"{"id":"m","thread_id":null,"author":"a","text":"t","ts_ms":1,"surprise":true}"#
        )
        .is_err());
    }

    #[test]
    fn failed_writes_leave_no_directory_and_oversized_versions_are_refused() {
        let guard = tempfile::tempdir().unwrap();
        let base = private_test_base(&guard);
        let (mut package, blobs) = sample();
        // A blob source that fails after the structure checks passed.
        let result = write_package(&base.join("fail"), &package, NOW, &mut |_| {
            Err(PackageError::Invalid("source unavailable"))
        });
        assert!(result.is_err());
        assert!(fs::symlink_metadata(base.join("fail")).is_err());
        // A record claiming a size beyond the per-blob limit is refused outright.
        package.files[0].versions[0].size = DEFAULT_MAX_BLOB_BYTES + 1;
        assert!(write_package(&base.join("big"), &package, NOW, &mut |id| Ok(blobs[id].clone()))
            .is_err());
        assert!(fs::symlink_metadata(base.join("big")).is_err());
    }
}
