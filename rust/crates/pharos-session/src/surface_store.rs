//! Durable right-panel `SurfaceStore` (REPORT §5.6).
//!
//! File tree under one Host data dir (the same single data dir that holds
//! `thread-bindings.json`):
//!
//! ```text
//! surfaces/index.json                                  {"version":1,"sessions":{…}}
//! surfaces/<sessionId>.json                            full SessionSurface snapshot
//! surfaces/<sessionId>/artifacts.json                  artifact manifest (sha256, counts)
//! surfaces/<sessionId>/blobs/<sha256>                  content-addressed bytes
//! surfaces/<sessionId>/diffs/<artifactId>.patch        unified diff text
//! surfaces/<sessionId>/terminal/index.json             terminal ring-buffer index
//! surfaces/<sessionId>/terminal/<streamId>.bin         capped ring buffer (2 MiB default)
//! surfaces/<sessionId>/commands/commands.json          command-log index
//! surfaces/<sessionId>/commands/<commandId>.log        capped command output
//! ```
//!
//! Guarantees (same discipline as `pharos-http/src/services/persist.rs`):
//! - every file write is atomic: serialize → temp file in the same directory →
//!   `fsync` → `rename`; a crash never leaves a half-written file behind.
//! - reads are strict: a missing file means "not created yet"; an existing empty,
//!   truncated, non-JSON or wrong-version file is a hard [`SurfaceStoreError::Corrupt`]
//!   error and is **never silently reset** to empty.
//! - retention caps are visible: eviction is oldest-first and reported through the
//!   returned `truncated`/`evicted` fields **and persisted** in the manifests
//!   (`truncated: true`), so the UI can never pretend data was complete.
//! - path components are percent-encoded (`[A-Za-z0-9_-]` kept), so a hostile
//!   session/artifact/stream id cannot escape the session directory.
//!
//! The store owns derived right-panel data only: `session_goals`/`session_todos`
//! in `goals.sqlite3` stay authoritative for the composer band (REPORT §5.6).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pharos_protocol::session_surface::SessionSurface;
use pharos_store_schema::{paths, surface_store};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::surface_sha256::sha256_hex;

/// Upper bound for any store path component (session/artifact/stream/command id).
pub const MAX_PATH_COMPONENT_BYTES: usize = 512;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Store failures.
#[derive(Debug, Error)]
pub enum SurfaceStoreError {
    #[error("surface store io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("surface store data is corrupt: {detail}")]
    Corrupt { detail: String },
    #[error("invalid surface store request: {message}")]
    Invalid { message: String },
}

impl SurfaceStoreError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    fn corrupt(path: &Path, detail: impl std::fmt::Display) -> Self {
        Self::Corrupt {
            detail: format!("{}: {detail}", path.display()),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid {
            message: message.into(),
        }
    }
}

/// Retention limits. Production uses [`SurfaceStoreLimits::default`], which is the
/// REPORT §5.6 contract; tests shrink the limits to exercise eviction cheaply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceStoreLimits {
    pub max_artifact_bytes_per_session: u64,
    pub max_terminal_bytes_per_stream: u64,
    pub max_terminal_streams: usize,
    pub max_commands: usize,
    pub max_command_output_bytes: u64,
}

impl Default for SurfaceStoreLimits {
    fn default() -> Self {
        Self {
            max_artifact_bytes_per_session: surface_store::MAX_ARTIFACT_BYTES_PER_SESSION,
            max_terminal_bytes_per_stream: surface_store::MAX_TERMINAL_BYTES_PER_STREAM,
            max_terminal_streams: surface_store::MAX_TERMINAL_STREAMS,
            max_commands: surface_store::MAX_COMMANDS,
            max_command_output_bytes: surface_store::MAX_COMMAND_OUTPUT_BYTES,
        }
    }
}

/// One session entry in `surfaces/index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceIndexEntry {
    pub revision: u64,
    pub updated_at: String,
    pub adapter_kind: String,
}

/// `surfaces/index.json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceIndex {
    pub version: u32,
    #[serde(default)]
    pub sessions: BTreeMap<String, SurfaceIndexEntry>,
}

impl Default for SurfaceIndex {
    fn default() -> Self {
        Self {
            version: surface_store::INDEX_VERSION,
            sessions: BTreeMap::new(),
        }
    }
}

/// One artifact in `artifacts.json` (bytes/diff live in their own files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceArtifactRecord {
    pub artifact_id: String,
    pub path: String,
    pub change: String,
    #[serde(default)]
    pub sha256: String,
    pub bytes: u64,
    #[serde(default)]
    pub diff_sha256: String,
    pub diff_bytes: u64,
    #[serde(default)]
    pub evicted: bool,
    #[serde(default)]
    pub oversized: bool,
}

impl SurfaceArtifactRecord {
    /// Minimal record; `sha256`/`bytes`/diff fields are filled by [`SurfaceStore::put_artifact`].
    pub fn new(
        artifact_id: impl Into<String>,
        path: impl Into<String>,
        change: impl Into<String>,
    ) -> Self {
        Self {
            artifact_id: artifact_id.into(),
            path: path.into(),
            change: change.into(),
            sha256: String::new(),
            bytes: 0,
            diff_sha256: String::new(),
            diff_bytes: 0,
            evicted: false,
            oversized: false,
        }
    }
}

/// `surfaces/<sessionId>/artifacts.json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceArtifactManifest {
    pub version: u32,
    pub total_bytes: u64,
    pub truncated: bool,
    #[serde(default)]
    pub items: Vec<SurfaceArtifactRecord>,
}

impl Default for SurfaceArtifactManifest {
    fn default() -> Self {
        Self {
            version: surface_store::ARTIFACTS_VERSION,
            total_bytes: 0,
            truncated: false,
            items: Vec::new(),
        }
    }
}

/// Result of [`SurfaceStore::put_artifact`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArtifact {
    pub sha256: String,
    pub bytes: u64,
    /// Artifact ids evicted by the retention cap during this write (oldest first).
    pub evicted: Vec<String>,
    pub truncated: bool,
}

/// One terminal ring-buffer stream record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStreamRecord {
    pub stream_id: String,
    pub total_bytes: u64,
    pub length: u64,
    pub window_start: u64,
    pub truncated: bool,
    pub updated_at: String,
}

/// `surfaces/<sessionId>/terminal/index.json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalIndex {
    pub version: u32,
    pub truncated: bool,
    #[serde(default)]
    pub streams: Vec<TerminalStreamRecord>,
}

impl Default for TerminalIndex {
    fn default() -> Self {
        Self {
            version: surface_store::TERMINAL_INDEX_VERSION,
            truncated: false,
            streams: Vec::new(),
        }
    }
}

/// Result of [`SurfaceStore::append_terminal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalAppend {
    pub stream_id: String,
    pub appended_bytes: u64,
    /// Total bytes ever written to the logical stream.
    pub total_bytes: u64,
    /// Bytes retained in the capped ring buffer.
    pub retained_bytes: u64,
    /// Logical offset of the first retained byte.
    pub window_start: u64,
    pub truncated: bool,
    /// Streams evicted by the per-session stream cap.
    pub evicted_streams: Vec<String>,
}

/// One terminal stream read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalStream {
    pub stream_id: String,
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub window_start: u64,
    pub truncated: bool,
}

/// One command-log record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRecord {
    pub command_id: String,
    pub total_bytes: u64,
    pub length: u64,
    pub truncated: bool,
    #[serde(default)]
    pub evicted: bool,
    pub updated_at: String,
}

/// `surfaces/<sessionId>/commands/commands.json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandIndex {
    pub version: u32,
    pub truncated: bool,
    #[serde(default)]
    pub commands: Vec<CommandRecord>,
}

impl Default for CommandIndex {
    fn default() -> Self {
        Self {
            version: surface_store::COMMANDS_INDEX_VERSION,
            truncated: false,
            commands: Vec::new(),
        }
    }
}

/// Result of [`SurfaceStore::append_command_output`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAppend {
    pub command_id: String,
    pub appended_bytes: u64,
    pub total_bytes: u64,
    pub retained_bytes: u64,
    pub truncated: bool,
    pub evicted_commands: Vec<String>,
}

/// One command log read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub command_id: String,
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub truncated: bool,
    pub evicted: bool,
}

/// Durable right-panel surface store.
#[derive(Debug, Clone)]
pub struct SurfaceStore {
    root: PathBuf,
    limits: SurfaceStoreLimits,
}

impl SurfaceStore {
    /// Open the store rooted at `<data_dir>/surfaces`; directories are created on
    /// first write, so a missing store is an empty store (never an error).
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, SurfaceStoreError> {
        Self::open_with_limits(data_dir, SurfaceStoreLimits::default())
    }

    /// Open with custom retention limits (tests / constrained hosts).
    pub fn open_with_limits(
        data_dir: impl AsRef<Path>,
        limits: SurfaceStoreLimits,
    ) -> Result<Self, SurfaceStoreError> {
        validate_limits(&limits)?;
        Ok(Self {
            root: data_dir.as_ref().join(paths::SURFACES_DIR),
            limits,
        })
    }

    /// Store root (`<data_dir>/surfaces`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Retention limits this store enforces.
    pub fn limits(&self) -> SurfaceStoreLimits {
        self.limits
    }

    // -----------------------------------------------------------------------
    // Snapshots + index
    // -----------------------------------------------------------------------

    /// Persist one `SessionSurface` snapshot and update `index.json`.
    ///
    /// Rejects a stale write (existing revision newer than the incoming one) so a
    /// racing older projection can never roll the stored surface back.
    pub fn write_snapshot(&self, surface: &SessionSurface) -> Result<(), SurfaceStoreError> {
        if surface.schema_version != surface_store::SNAPSHOT_SCHEMA_VERSION {
            return Err(SurfaceStoreError::invalid(format!(
                "unsupported snapshot schemaVersion {} (expected {})",
                surface.schema_version,
                surface_store::SNAPSHOT_SCHEMA_VERSION
            )));
        }
        if surface.session_id.trim().is_empty() {
            return Err(SurfaceStoreError::invalid("sessionId must not be empty"));
        }
        let path = self.session_snapshot_path(&surface.session_id)?;
        if let Some(existing) = self.read_snapshot(&surface.session_id)?
            && existing.revision > surface.revision
        {
            return Err(SurfaceStoreError::invalid(format!(
                "stale snapshot for {}: stored revision {} > incoming {}",
                surface.session_id, existing.revision, surface.revision
            )));
        }
        self.write_json_atomic(&path, surface)?;
        let mut index = self.read_index()?;
        index.sessions.insert(
            surface.session_id.clone(),
            SurfaceIndexEntry {
                revision: surface.revision,
                updated_at: surface.generated_at.clone(),
                adapter_kind: surface.adapter_kind.clone(),
            },
        );
        self.write_json_atomic(&self.index_path(), &index)
    }

    /// Read one snapshot; `Ok(None)` when the session was never written.
    pub fn read_snapshot(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionSurface>, SurfaceStoreError> {
        let path = self.session_snapshot_path(session_id)?;
        self.read_versioned::<SessionSurface>(
            &path,
            surface_store::SNAPSHOT_SCHEMA_VERSION,
            |surface| surface.schema_version,
        )
    }

    /// Read the store index (`index.json`).
    pub fn read_index(&self) -> Result<SurfaceIndex, SurfaceStoreError> {
        Ok(self
            .read_versioned::<SurfaceIndex>(
                &self.index_path(),
                surface_store::INDEX_VERSION,
                |index| index.version,
            )?
            .unwrap_or_default())
    }

    /// Indexed sessions, sorted by session id.
    pub fn list_sessions(&self) -> Result<Vec<(String, SurfaceIndexEntry)>, SurfaceStoreError> {
        Ok(self.read_index()?.sessions.into_iter().collect())
    }

    // -----------------------------------------------------------------------
    // Artifacts / blobs / diffs
    // -----------------------------------------------------------------------

    /// Store artifact content (deduped by sha256) + optional unified diff and update
    /// the artifact manifest, evicting oldest-first above the byte cap.
    pub fn put_artifact(
        &self,
        session_id: &str,
        record: SurfaceArtifactRecord,
        content: &[u8],
        diff: Option<&str>,
    ) -> Result<StoredArtifact, SurfaceStoreError> {
        self.put_artifact_with_optional_content(session_id, record, Some(content), diff)
    }

    /// Store an artifact whose content may not have been captured (diff only).
    ///
    /// `content: None` records the diff and manifest entry but stores **no blob**
    /// and leaves `sha256` empty, so `read_blob`-based routes can answer
    /// `artifactNotFound` instead of serving a fabricated empty file (the same
    /// honesty rule as the rest of the surface).
    pub fn put_artifact_with_optional_content(
        &self,
        session_id: &str,
        mut record: SurfaceArtifactRecord,
        content: Option<&[u8]>,
        diff: Option<&str>,
    ) -> Result<StoredArtifact, SurfaceStoreError> {
        if record.artifact_id.trim().is_empty() {
            return Err(SurfaceStoreError::invalid("artifactId must not be empty"));
        }
        if record.path.trim().is_empty() {
            return Err(SurfaceStoreError::invalid(
                "artifact path must not be empty",
            ));
        }
        if record.change.trim().is_empty() {
            return Err(SurfaceStoreError::invalid(
                "artifact change must not be empty",
            ));
        }

        let session_dir = self.session_dir(session_id)?;
        match content {
            Some(content) => {
                record.sha256 = sha256_hex(content);
                record.bytes = content.len() as u64;
            }
            None => {
                // Content never captured: keep the manifest honest (empty sha256)
                // so the content route cannot serve anything.
                record.sha256.clear();
                record.bytes = 0;
            }
        }
        record.diff_sha256.clear();
        record.diff_bytes = 0;

        let mut evicted = Vec::new();
        let mut truncated = false;

        if record.oversized {
            // oversized marker already set by the caller (from the section payload)
        } else if record.bytes > self.limits.max_artifact_bytes_per_session {
            // Never store (or silently drop) an oversized blob: the record stays
            // visible with oversized/evicted markers and the section is truncated.
            record.oversized = true;
            record.evicted = true;
            truncated = true;
        } else {
            record.oversized = false;
            if let Some(content) = content {
                let blob_path = session_dir
                    .join(surface_store::BLOBS_DIR)
                    .join(&record.sha256);
                if !blob_path.is_file() {
                    self.write_bytes_atomic(&blob_path, content)?;
                }
            }
            if let Some(diff_text) = diff {
                record.diff_sha256 = sha256_hex(diff_text.as_bytes());
                record.diff_bytes = diff_text.len() as u64;
                let diff_path = self.artifact_diff_path(&session_dir, &record.artifact_id)?;
                self.write_bytes_atomic(&diff_path, diff_text.as_bytes())?;
            }
        }

        // Capture the stored digest/size before the record is moved into the
        // manifest (the caller learns what was durable even if eviction follows).
        let stored_sha256 = record.sha256.clone();
        let stored_bytes = record.bytes;
        let mut manifest = self.artifact_manifest(session_id)?;
        // Full replace for the same artifact id (re-captured diff/content).
        manifest
            .items
            .retain(|item| item.artifact_id != record.artifact_id);
        manifest.items.push(record);
        manifest.truncated |= truncated;
        loop {
            let total: u64 = manifest
                .items
                .iter()
                .filter(|item| !item.evicted)
                .map(|item| item.bytes)
                .sum();
            if total <= self.limits.max_artifact_bytes_per_session {
                manifest.total_bytes = total;
                break;
            }
            let Some(index) = manifest.items.iter().position(|item| !item.evicted) else {
                manifest.total_bytes = 0;
                break;
            };
            manifest.items[index].evicted = true;
            evicted.push(manifest.items[index].artifact_id.clone());
            truncated = true;
            manifest.truncated = true;
        }
        self.cleanup_evicted_artifact_files(&session_dir, &manifest)?;
        self.write_json_atomic(&self.artifacts_path(&session_dir), &manifest)?;

        Ok(StoredArtifact {
            sha256: stored_sha256,
            bytes: stored_bytes,
            evicted,
            truncated,
        })
    }

    /// Read the artifact manifest (empty manifest when never written).
    pub fn artifact_manifest(
        &self,
        session_id: &str,
    ) -> Result<SurfaceArtifactManifest, SurfaceStoreError> {
        let session_dir = self.session_dir(session_id)?;
        Ok(self
            .read_versioned::<SurfaceArtifactManifest>(
                &self.artifacts_path(&session_dir),
                surface_store::ARTIFACTS_VERSION,
                |manifest| manifest.version,
            )?
            .unwrap_or_default())
    }

    /// Read one content-addressed blob; `Ok(None)` when absent.
    pub fn read_blob(
        &self,
        session_id: &str,
        sha256: &str,
    ) -> Result<Option<Vec<u8>>, SurfaceStoreError> {
        validate_sha256(sha256)?;
        let path = self
            .session_dir(session_id)?
            .join(surface_store::BLOBS_DIR)
            .join(sha256);
        self.read_bytes(&path)
    }

    /// Read one artifact's unified diff; `Ok(None)` when absent.
    pub fn read_diff(
        &self,
        session_id: &str,
        artifact_id: &str,
    ) -> Result<Option<String>, SurfaceStoreError> {
        let session_dir = self.session_dir(session_id)?;
        let path = self.artifact_diff_path(&session_dir, artifact_id)?;
        let Some(bytes) = self.read_bytes(&path)? else {
            return Ok(None);
        };
        String::from_utf8(bytes).map(Some).map_err(|error| {
            SurfaceStoreError::corrupt(&path, format!("diff is not UTF-8: {error}"))
        })
    }

    // -----------------------------------------------------------------------
    // Terminal ring buffers
    // -----------------------------------------------------------------------

    /// Append terminal bytes, keeping a capped ring buffer per stream and at most
    /// `max_terminal_streams` streams (oldest first evicted).
    pub fn append_terminal(
        &self,
        session_id: &str,
        stream_id: &str,
        chunk: &[u8],
        now: &str,
    ) -> Result<TerminalAppend, SurfaceStoreError> {
        let terminal_dir = self
            .session_dir(session_id)?
            .join(surface_store::TERMINAL_DIR);
        let stream_bin = terminal_dir.join(format!("{}.bin", encode_component(stream_id)?));
        let index_path = terminal_dir.join(surface_store::TERMINAL_INDEX_FILE);
        let mut index = self
            .read_versioned::<TerminalIndex>(
                &index_path,
                surface_store::TERMINAL_INDEX_VERSION,
                |index| index.version,
            )?
            .unwrap_or_default();

        let existing = self.read_bytes(&stream_bin)?.unwrap_or_default();
        let mut record = index
            .streams
            .iter()
            .position(|record| record.stream_id == stream_id)
            .map(|position| index.streams.remove(position))
            .unwrap_or_else(|| TerminalStreamRecord {
                stream_id: stream_id.to_string(),
                total_bytes: 0,
                length: 0,
                window_start: 0,
                truncated: false,
                updated_at: now.to_string(),
            });

        let mut combined = existing;
        combined.extend_from_slice(chunk);
        let mut truncated = record.truncated;
        let cap = self.limits.max_terminal_bytes_per_stream as usize;
        if combined.len() > cap {
            let drop = combined.len() - cap;
            combined.drain(..drop);
            record.window_start += drop as u64;
            truncated = true;
        }
        self.write_bytes_atomic(&stream_bin, &combined)?;
        record.total_bytes = record.total_bytes.saturating_add(chunk.len() as u64);
        record.length = combined.len() as u64;
        record.truncated = truncated;
        record.updated_at = now.to_string();
        let total_bytes = record.total_bytes;
        let retained_bytes = record.length;
        let window_start = record.window_start;
        index.streams.push(record);

        let mut evicted_streams = Vec::new();
        while index.streams.len() > self.limits.max_terminal_streams {
            let victim = index.streams.remove(0);
            evicted_streams.push(victim.stream_id);
            index.truncated = true;
        }
        self.write_json_atomic(&index_path, &index)?;
        for victim in &evicted_streams {
            let victim_bin = terminal_dir.join(format!("{}.bin", encode_component(victim)?));
            let _ = fs::remove_file(victim_bin);
        }

        Ok(TerminalAppend {
            stream_id: stream_id.to_string(),
            appended_bytes: chunk.len() as u64,
            total_bytes,
            retained_bytes,
            window_start,
            truncated,
            evicted_streams,
        })
    }

    /// Read one terminal ring buffer; `Ok(None)` when the stream is unknown.
    pub fn read_terminal(
        &self,
        session_id: &str,
        stream_id: &str,
    ) -> Result<Option<TerminalStream>, SurfaceStoreError> {
        let terminal_dir = self
            .session_dir(session_id)?
            .join(surface_store::TERMINAL_DIR);
        let index = self
            .read_versioned::<TerminalIndex>(
                &terminal_dir.join(surface_store::TERMINAL_INDEX_FILE),
                surface_store::TERMINAL_INDEX_VERSION,
                |index| index.version,
            )?
            .unwrap_or_default();
        let Some(record) = index
            .streams
            .iter()
            .find(|record| record.stream_id == stream_id)
        else {
            return Ok(None);
        };
        let path = terminal_dir.join(format!("{}.bin", encode_component(stream_id)?));
        let bytes = self.read_bytes(&path)?.unwrap_or_default();
        Ok(Some(TerminalStream {
            stream_id: record.stream_id.clone(),
            bytes,
            total_bytes: record.total_bytes,
            window_start: record.window_start,
            truncated: record.truncated,
        }))
    }

    // -----------------------------------------------------------------------
    // Command logs
    // -----------------------------------------------------------------------

    /// Append command output, retaining the first `max_command_output_bytes` bytes
    /// per command and at most `max_commands` logs (oldest first evicted).
    ///
    /// Command output pages are offset based (`offset`/`limit` in REPORT §5.5), so
    /// the retained window starts at 0 and later bytes are `truncated` — never a
    /// silently mid-log window.
    pub fn append_command_output(
        &self,
        session_id: &str,
        command_id: &str,
        chunk: &[u8],
        now: &str,
    ) -> Result<CommandAppend, SurfaceStoreError> {
        let commands_dir = self
            .session_dir(session_id)?
            .join(surface_store::COMMANDS_DIR);
        let log_path = commands_dir.join(format!("{}.log", encode_component(command_id)?));
        let index_path = commands_dir.join(surface_store::COMMANDS_INDEX_FILE);
        let mut index = self
            .read_versioned::<CommandIndex>(
                &index_path,
                surface_store::COMMANDS_INDEX_VERSION,
                |index| index.version,
            )?
            .unwrap_or_default();

        let mut record = index
            .commands
            .iter()
            .position(|record| record.command_id == command_id)
            .map(|position| index.commands.remove(position))
            .unwrap_or_else(|| CommandRecord {
                command_id: command_id.to_string(),
                total_bytes: 0,
                length: 0,
                truncated: false,
                evicted: false,
                updated_at: now.to_string(),
            });

        let mut stored = self.read_bytes(&log_path)?.unwrap_or_default();
        let mut truncated = record.truncated;
        let cap = self.limits.max_command_output_bytes as usize;
        if stored.len() < cap {
            let take = (cap - stored.len()).min(chunk.len());
            stored.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                truncated = true;
            }
        } else if !chunk.is_empty() {
            truncated = true;
        }
        self.write_bytes_atomic(&log_path, &stored)?;
        record.total_bytes = record.total_bytes.saturating_add(chunk.len() as u64);
        record.length = stored.len() as u64;
        record.truncated = truncated;
        record.updated_at = now.to_string();
        let total_bytes = record.total_bytes;
        let retained_bytes = record.length;
        index.commands.push(record);

        let mut evicted_commands = Vec::new();
        while index.commands.len() > self.limits.max_commands {
            let victim = index.commands.remove(0);
            evicted_commands.push(victim.command_id);
            index.truncated = true;
        }
        self.write_json_atomic(&index_path, &index)?;
        for victim in &evicted_commands {
            let victim_log = commands_dir.join(format!("{}.log", encode_component(victim)?));
            let _ = fs::remove_file(victim_log);
        }

        Ok(CommandAppend {
            command_id: command_id.to_string(),
            appended_bytes: chunk.len() as u64,
            total_bytes,
            retained_bytes,
            truncated,
            evicted_commands,
        })
    }

    /// Read one retained command output; `Ok(None)` when the command is unknown.
    pub fn read_command_output(
        &self,
        session_id: &str,
        command_id: &str,
    ) -> Result<Option<CommandOutput>, SurfaceStoreError> {
        let commands_dir = self
            .session_dir(session_id)?
            .join(surface_store::COMMANDS_DIR);
        let index = self
            .read_versioned::<CommandIndex>(
                &commands_dir.join(surface_store::COMMANDS_INDEX_FILE),
                surface_store::COMMANDS_INDEX_VERSION,
                |index| index.version,
            )?
            .unwrap_or_default();
        let Some(record) = index
            .commands
            .iter()
            .find(|record| record.command_id == command_id)
        else {
            return Ok(None);
        };
        let path = commands_dir.join(format!("{}.log", encode_component(command_id)?));
        let bytes = self.read_bytes(&path)?.unwrap_or_default();
        Ok(Some(CommandOutput {
            command_id: record.command_id.clone(),
            bytes,
            total_bytes: record.total_bytes,
            truncated: record.truncated,
            evicted: record.evicted,
        }))
    }

    // -----------------------------------------------------------------------
    // Paths + atomic IO
    // -----------------------------------------------------------------------

    fn index_path(&self) -> PathBuf {
        self.root.join(surface_store::INDEX_FILE)
    }

    fn session_snapshot_path(&self, session_id: &str) -> Result<PathBuf, SurfaceStoreError> {
        Ok(self
            .root
            .join(format!("{}.json", encode_component(session_id)?)))
    }

    fn session_dir(&self, session_id: &str) -> Result<PathBuf, SurfaceStoreError> {
        Ok(self.root.join(encode_component(session_id)?))
    }

    fn artifacts_path(&self, session_dir: &Path) -> PathBuf {
        session_dir.join(surface_store::ARTIFACTS_FILE)
    }

    fn artifact_diff_path(
        &self,
        session_dir: &Path,
        artifact_id: &str,
    ) -> Result<PathBuf, SurfaceStoreError> {
        Ok(session_dir
            .join(surface_store::DIFFS_DIR)
            .join(format!("{}.patch", encode_component(artifact_id)?)))
    }

    fn cleanup_evicted_artifact_files(
        &self,
        session_dir: &Path,
        manifest: &SurfaceArtifactManifest,
    ) -> Result<(), SurfaceStoreError> {
        let mut keep_blobs = std::collections::BTreeSet::new();
        let mut keep_diffs = std::collections::BTreeSet::new();
        for item in manifest.items.iter().filter(|item| !item.evicted) {
            if !item.sha256.is_empty() {
                keep_blobs.insert(item.sha256.clone());
            }
            if !item.diff_sha256.is_empty() {
                keep_diffs.insert(item.diff_sha256.clone());
            }
        }
        let blobs_dir = session_dir.join(surface_store::BLOBS_DIR);
        if let Ok(entries) = fs::read_dir(&blobs_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !keep_blobs.contains(&name) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let diffs_dir = session_dir.join(surface_store::DIFFS_DIR);
        let kept_diff_files: std::collections::BTreeSet<String> = manifest
            .items
            .iter()
            .filter(|item| !item.evicted && !item.diff_sha256.is_empty())
            .filter_map(|item| {
                self.artifact_diff_path(session_dir, &item.artifact_id)
                    .ok()
                    .and_then(|path| {
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
            })
            .collect();
        if let Ok(entries) = fs::read_dir(&diffs_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !kept_diff_files.contains(&name) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }

    fn read_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, SurfaceStoreError> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(SurfaceStoreError::io(path, source)),
        }
    }

    fn read_versioned<T: DeserializeOwned>(
        &self,
        path: &Path,
        expected_version: u32,
        version_of: impl Fn(&T) -> u32,
    ) -> Result<Option<T>, SurfaceStoreError> {
        let Some(bytes) = self.read_bytes(path)? else {
            return Ok(None);
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Err(SurfaceStoreError::corrupt(path, "store file is empty"));
        }
        let document: T = serde_json::from_slice(&bytes)
            .map_err(|error| SurfaceStoreError::corrupt(path, format!("invalid JSON: {error}")))?;
        let version = version_of(&document);
        if version != expected_version {
            return Err(SurfaceStoreError::corrupt(
                path,
                format!("unsupported version {version} (expected {expected_version})"),
            ));
        }
        Ok(Some(document))
    }

    /// Atomic write: temp file in the same directory → `fsync` → `rename`.
    fn write_bytes_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), SurfaceStoreError> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|source| SurfaceStoreError::io(parent, source))?;
        }
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "surface".to_string());
        let temp_path =
            path.with_file_name(format!(".{file_name}.tmp.{}.{counter}", std::process::id()));
        let write_result = (|| -> Result<(), std::io::Error> {
            let mut file = fs::File::create(&temp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(source) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(SurfaceStoreError::io(&temp_path, source));
        }
        fs::rename(&temp_path, path).map_err(|source| {
            let _ = fs::remove_file(&temp_path);
            SurfaceStoreError::io(path, source)
        })
    }

    fn write_json_atomic<T: Serialize>(
        &self,
        path: &Path,
        value: &T,
    ) -> Result<(), SurfaceStoreError> {
        let mut bytes = serde_json::to_vec_pretty(value)
            .map_err(|error| SurfaceStoreError::corrupt(path, format!("serialize: {error}")))?;
        bytes.push(b'\n');
        self.write_bytes_atomic(path, &bytes)
    }
}

/// Current UTC time formatted as RFC3339 (store metadata timestamps).
pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// Encode one id as a single safe file-system path component.
///
/// `[A-Za-z0-9_-]` are kept; every other byte (including `/`, `\`, `.` and control
/// characters) is percent-encoded, so `..` cannot appear in a path component and
/// a hostile vendor id cannot escape the session directory.
pub fn encode_component(value: &str) -> Result<String, SurfaceStoreError> {
    if value.trim().is_empty() {
        return Err(SurfaceStoreError::invalid("id must not be empty"));
    }
    if value.len() > MAX_PATH_COMPONENT_BYTES {
        return Err(SurfaceStoreError::invalid(format!(
            "id is longer than {MAX_PATH_COMPONENT_BYTES} bytes"
        )));
    }
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => encoded.push(*byte as char),
            _ => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                encoded.push('%');
                encoded.push(HEX[(byte >> 4) as usize] as char);
                encoded.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    Ok(encoded)
}

fn validate_sha256(value: &str) -> Result<(), SurfaceStoreError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(SurfaceStoreError::invalid(
            "sha256 must be 64 hexadecimal characters",
        ));
    }
    Ok(())
}

fn validate_limits(limits: &SurfaceStoreLimits) -> Result<(), SurfaceStoreError> {
    if limits.max_artifact_bytes_per_session == 0
        || limits.max_terminal_bytes_per_stream == 0
        || limits.max_terminal_streams == 0
        || limits.max_commands == 0
        || limits.max_command_output_bytes == 0
    {
        return Err(SurfaceStoreError::invalid(
            "surface store retention limits must be non-zero",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_component_encoding_cannot_escape() {
        assert_eq!(encode_component("abc-123_X").expect("safe"), "abc-123_X");
        assert_eq!(encode_component("a/b").expect("slash"), "a%2fb");
        assert_eq!(encode_component("../a").expect("traversal"), "%2e%2e%2fa");
        assert_eq!(encode_component("a\nb").expect("newline"), "a%0ab");
        assert!(!encode_component("..").expect("dots").contains('.'));
        assert!(encode_component("").is_err());
        assert!(encode_component("   ").is_err());
        assert!(encode_component(&"x".repeat(MAX_PATH_COMPONENT_BYTES + 1)).is_err());
    }

    #[test]
    fn sha256_parameter_must_be_a_digest() {
        assert!(validate_sha256(&"a".repeat(64)).is_ok());
        assert!(validate_sha256("../escape").is_err());
        assert!(validate_sha256("").is_err());
        assert!(validate_sha256(&"g".repeat(64)).is_err());
    }

    #[test]
    fn limits_must_be_non_zero() {
        let mut limits = SurfaceStoreLimits::default();
        assert!(validate_limits(&limits).is_ok());
        limits.max_commands = 0;
        assert!(validate_limits(&limits).is_err());
    }
}
