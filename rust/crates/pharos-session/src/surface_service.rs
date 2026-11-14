//! Right-panel `SurfaceHub` — the session-side service the HTTP/WS layer and the
//! adapters share (REPORT §9 Phase 2/3).
//!
//! [`SurfaceHub`] owns one in-memory [`SurfaceProjection`] per session plus the
//! optional durable [`SurfaceStore`]. Adapters feed
//! [`pharos_api::SurfaceIngestItem`]s; the hub applies section events to the
//! projection, persists the small snapshot, writes large payloads (artifact
//! bytes/diffs, terminal ring buffers, command logs) to the store, and broadcasts
//! revision/terminal notices to the WebSocket pumps.
//!
//! Layering: this module has no HTTP types (axum), no adapter imports and no UI
//! concerns. It is the only place that touches the [`SurfaceStore`] for the
//! routes, so the HTTP layer can stay a thin mapper over this service.
//!
//! Honesty rules enforced here (same as the projection/store):
//! - a section whose capability is `unsupported`/`unverified` is never served:
//!   [`SurfaceServiceError::SectionUnsupported`] (HTTP 404 `sectionUnsupported`);
//! - absent data is [`SurfaceServiceError::NotFound`] (HTTP 404), never a fake
//!   body;
//! - store corruption propagates as an error, never a silent empty surface;
//! - terminal control (input/resize) has no provider channel yet, so the WS layer
//!   answers an explicit `terminal.controlUnsupported` frame instead of pretending.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use pharos_api::{
    CommandOutputPage, FileTreeNode, FileTreePage, SurfaceArtifactBlob, SurfaceIngestItem,
};
use pharos_protocol::session_surface::{
    ArtifactItem, PreviewSection, SessionSurface, SurfaceAdapterKind, SurfaceEvent,
    SurfaceSectionKind, SurfaceSections, surface_capability,
};
use thiserror::Error;
use tokio::sync::broadcast;

use crate::surface::{SurfaceProjection, SurfaceProjectionError, SurfaceUpdate, now_rfc3339};
use crate::surface_store::{
    StoredArtifact, SurfaceArtifactRecord, SurfaceStore, SurfaceStoreError,
};

/// Largest artifact/image body served inline over HTTP. Larger content is an
/// explicit `contentTooLarge` error (the UI must use a provider's own viewer).
pub const MAX_INLINE_CONTENT_BYTES: u64 = 8 * 1024 * 1024;

/// Default lazy file-tree depth (one level below the requested directory).
pub const DEFAULT_TREE_DEPTH: u8 = 1;
/// Hard cap for the `depth` query parameter.
pub const MAX_TREE_DEPTH: u8 = 10;
/// Hard cap for one file-tree page.
pub const MAX_TREE_ENTRIES: usize = 2_000;

/// Default command-output page size in bytes.
pub const DEFAULT_COMMAND_PAGE_BYTES: u64 = 16 * 1024;
/// Hard cap for one command-output page.
pub const MAX_COMMAND_PAGE_BYTES: u64 = 256 * 1024;

/// Capacity of the in-process WS broadcast channels.
const BROADCAST_CAPACITY: usize = 256;

/// Surface service failures mapped onto the additive HTTP error codes.
#[derive(Debug, Error)]
pub enum SurfaceServiceError {
    /// Unknown session, or a visible section that has no data yet.
    #[error("surface data not found for session {session_id}")]
    NotFound { session_id: String },
    /// The adapter cannot supply this section (capability honesty).
    #[error(
        "section {section:?} is not available for session {session_id} \
         (capability {capability}): {reason}"
    )]
    SectionUnsupported {
        session_id: String,
        section: SurfaceSectionKind,
        capability: String,
        reason: String,
    },
    /// Unknown artifact / image / event id.
    #[error("artifact {artifact_id} not found")]
    ArtifactNotFound { artifact_id: String },
    /// Content exceeds the inline HTTP cap.
    #[error("content is too large: {bytes} bytes exceed the {limit}-byte inline cap")]
    ContentTooLarge { bytes: u64, limit: u64 },
    /// The adapter has no preview channel (capability honesty).
    #[error("preview is not available for session {session_id}: {reason}")]
    PreviewUnsupported { session_id: String, reason: String },
    /// Bad request (relative/traversal path, malformed page parameters, …).
    #[error("invalid surface request: {message}")]
    InvalidRequest { message: String },
    /// Durable store failure (corruption is never silently swallowed).
    #[error("surface store: {0}")]
    Store(#[from] SurfaceStoreError),
    /// Projection failure (foreign session / unsupported section / bad time).
    #[error("surface projection: {0}")]
    Projection(#[from] SurfaceProjectionError),
    /// Internal/configuration failure (missing store, lock poisoning, …).
    #[error("surface service internal error: {message}")]
    Internal { message: String },
}

/// One broadcast detail after an applied section event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceUpdateNotice {
    pub session_id: String,
    pub revision: u64,
    pub section: SurfaceSectionKind,
    pub section_revision: u64,
}

/// One broadcast terminal output chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalNotice {
    pub session_id: String,
    pub stream_id: String,
    pub chunk: Vec<u8>,
    /// Total bytes ever written to the logical stream.
    pub total_bytes: u64,
    /// Logical offset of the first retained byte.
    pub window_start: u64,
    pub truncated: bool,
}

/// Artifact/image content read for the lazy HTTP endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceContent {
    pub artifact_id: String,
    pub path: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    /// True when this is the unified diff rather than the content bytes.
    pub from_diff: bool,
}

/// Image bytes read for `GET …/surface/images/{imageId}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceImage {
    pub image_id: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

struct HubInner {
    projections: HashMap<String, SurfaceProjection>,
    updates: broadcast::Sender<SurfaceUpdateNotice>,
    terminal: broadcast::Sender<TerminalNotice>,
}

/// Session-side right-panel service (projection + durable store + broadcasts).
pub struct SurfaceHub {
    store: Option<SurfaceStore>,
    inner: Mutex<HubInner>,
}

impl std::fmt::Debug for SurfaceHub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SurfaceHub")
            .field("store", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for SurfaceHub {
    fn default() -> Self {
        Self::new()
    }
}

impl SurfaceHub {
    /// In-memory hub (tests / fake server): no durable surface store.
    pub fn new() -> Self {
        Self::with_optional_store(None)
    }

    /// Hub backed by a durable [`SurfaceStore`] (production wiring).
    pub fn with_store(store: SurfaceStore) -> Self {
        Self::with_optional_store(Some(store))
    }

    fn with_optional_store(store: Option<SurfaceStore>) -> Self {
        let (updates, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (terminal, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            store,
            inner: Mutex::new(HubInner {
                projections: HashMap::new(),
                updates,
                terminal,
            }),
        }
    }

    /// Durable store, when this hub is file-backed.
    pub fn store(&self) -> Option<&SurfaceStore> {
        self.store.as_ref()
    }

    fn lock(&self) -> Result<MutexGuard<'_, HubInner>, SurfaceServiceError> {
        self.inner
            .lock()
            .map_err(|_| SurfaceServiceError::Internal {
                message: "surface hub lock poisoned".to_string(),
            })
    }

    /// Register a session's adapter kind (idempotent). Restores the projection
    /// from the durable snapshot when one exists, preserving revisions.
    pub fn open_session(
        &self,
        session_id: &str,
        adapter: SurfaceAdapterKind,
    ) -> Result<(), SurfaceServiceError> {
        let mut inner = self.lock()?;
        if inner.projections.contains_key(session_id) {
            return Ok(());
        }
        let stored = match self.store.as_ref() {
            Some(store) => store.read_snapshot(session_id)?,
            None => None,
        };
        let projection = match stored {
            Some(surface) => SurfaceProjection::from_snapshot(surface).ok_or_else(|| {
                SurfaceServiceError::Internal {
                    message: format!(
                        "stored surface for {session_id} is not contract-valid; \
                             refusing to silently reset it"
                    ),
                }
            })?,
            None => SurfaceProjection::new(session_id, adapter),
        };
        inner.projections.insert(session_id.to_string(), projection);
        Ok(())
    }

    /// Current snapshot: live projection, else the durable snapshot (restart
    /// read path). `None` when neither exists.
    pub fn snapshot(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionSurface>, SurfaceServiceError> {
        {
            let inner = self.lock()?;
            if let Some(projection) = inner.projections.get(session_id) {
                return Ok(Some(projection.snapshot()));
            }
        }
        match self.store.as_ref() {
            Some(store) => Ok(store.read_snapshot(session_id)?),
            None => Ok(None),
        }
    }

    /// One section payload (JSON object incl. its revision/updatedAt/source meta).
    pub fn section(
        &self,
        session_id: &str,
        kind: SurfaceSectionKind,
    ) -> Result<serde_json::Value, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, kind);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::SectionUnsupported {
                session_id: session_id.to_string(),
                section: kind,
                capability: capability.as_str().to_string(),
                reason: capability_reason(&snapshot, kind),
            });
        }
        let sections = serde_json::to_value(&snapshot.sections).map_err(|error| {
            SurfaceServiceError::Internal {
                message: format!("serialize surface sections: {error}"),
            }
        })?;
        match sections.get(kind.as_str()) {
            Some(value) => Ok(value.clone()),
            None => Err(SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            }),
        }
    }

    /// Lazy project file tree page (host-derived; requires a visible
    /// `projectTree` section with a `cwd`/`roots`).
    pub fn query_tree(
        &self,
        session_id: &str,
        path: Option<&str>,
        depth: Option<u8>,
    ) -> Result<FileTreePage, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, SurfaceSectionKind::ProjectTree);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::SectionUnsupported {
                session_id: session_id.to_string(),
                section: SurfaceSectionKind::ProjectTree,
                capability: capability.as_str().to_string(),
                reason: capability_reason(&snapshot, SurfaceSectionKind::ProjectTree),
            });
        }
        let section = snapshot.sections.project_tree.as_ref().ok_or_else(|| {
            SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            }
        })?;
        let mut roots: Vec<String> = Vec::new();
        if let Some(cwd) = section.cwd.as_ref().filter(|cwd| !cwd.trim().is_empty()) {
            roots.push(cwd.clone());
        }
        for root in &section.roots {
            if !root.trim().is_empty() && !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        if roots.is_empty() {
            return Err(SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            });
        }
        let requested = path
            .map(|value| value.to_string())
            .or_else(|| section.cwd.clone())
            .unwrap_or_else(|| roots[0].clone());
        if !Path::new(&requested).is_absolute() {
            return Err(SurfaceServiceError::InvalidRequest {
                message: format!("tree path must be absolute, got {requested:?}"),
            });
        }
        let Some((canonical_root, canonical_path)) = resolve_in_roots(&requested, &roots)? else {
            return Err(SurfaceServiceError::InvalidRequest {
                message: format!("tree path {requested:?} is outside the session workspace roots"),
            });
        };
        let depth = depth.unwrap_or(DEFAULT_TREE_DEPTH).clamp(1, MAX_TREE_DEPTH);
        let mut entries = Vec::new();
        let mut truncated = false;
        collect_tree_entries(
            &canonical_path,
            depth,
            MAX_TREE_ENTRIES,
            &mut entries,
            &mut truncated,
        );
        let _ = canonical_root;
        Ok(FileTreePage {
            path: canonical_path.display().to_string(),
            entries,
            truncated,
        })
    }

    /// Artifact bytes (`as=content`) or unified diff (`as=diff`).
    pub fn content(
        &self,
        session_id: &str,
        artifact_id: &str,
        as_diff: bool,
    ) -> Result<SurfaceContent, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, SurfaceSectionKind::Artifacts);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::SectionUnsupported {
                session_id: session_id.to_string(),
                section: SurfaceSectionKind::Artifacts,
                capability: capability.as_str().to_string(),
                reason: capability_reason(&snapshot, SurfaceSectionKind::Artifacts),
            });
        }
        let artifacts =
            snapshot
                .sections
                .artifacts
                .as_ref()
                .ok_or_else(|| SurfaceServiceError::NotFound {
                    session_id: session_id.to_string(),
                })?;
        let item = find_artifact(&artifacts.items, artifact_id).ok_or_else(|| {
            SurfaceServiceError::ArtifactNotFound {
                artifact_id: artifact_id.to_string(),
            }
        })?;
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: artifact_id.to_string(),
            })?;
        let manifest = store.artifact_manifest(session_id)?;
        let record = manifest
            .items
            .iter()
            .find(|record| record.artifact_id == item.id)
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: artifact_id.to_string(),
            })?;
        if as_diff {
            let diff = store
                .read_diff(session_id, &record.artifact_id)?
                .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                    artifact_id: artifact_id.to_string(),
                })?;
            let bytes = diff.into_bytes();
            check_inline_size(bytes.len() as u64)?;
            return Ok(SurfaceContent {
                artifact_id: item.id.clone(),
                path: record.path.clone(),
                content_type: "text/x-diff".to_string(),
                bytes,
                from_diff: true,
            });
        }
        if record.sha256.is_empty() {
            return Err(SurfaceServiceError::ArtifactNotFound {
                artifact_id: artifact_id.to_string(),
            });
        }
        let bytes = store
            .read_blob(session_id, &record.sha256)?
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: artifact_id.to_string(),
            })?;
        check_inline_size(bytes.len() as u64)?;
        Ok(SurfaceContent {
            artifact_id: item.id.clone(),
            path: record.path.clone(),
            content_type: content_type_for(&record.path).to_string(),
            bytes,
            from_diff: false,
        })
    }

    /// Image bytes for `GET …/surface/images/{imageId}`.
    ///
    /// Ingestion stores image bytes through the artifact manifest keyed by the
    /// image id (documented contract in `PHASE-2-DONE.md`), so no second blob
    /// namespace is needed.
    pub fn image(
        &self,
        session_id: &str,
        image_id: &str,
    ) -> Result<SurfaceImage, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, SurfaceSectionKind::Images);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::SectionUnsupported {
                session_id: session_id.to_string(),
                section: SurfaceSectionKind::Images,
                capability: capability.as_str().to_string(),
                reason: capability_reason(&snapshot, SurfaceSectionKind::Images),
            });
        }
        let images =
            snapshot
                .sections
                .images
                .as_ref()
                .ok_or_else(|| SurfaceServiceError::NotFound {
                    session_id: session_id.to_string(),
                })?;
        let item = images
            .items
            .iter()
            .find(|item| item.id == image_id)
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: image_id.to_string(),
            })?;
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: image_id.to_string(),
            })?;
        let manifest = store.artifact_manifest(session_id)?;
        let record = manifest
            .items
            .iter()
            .find(|record| record.artifact_id == item.id)
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: image_id.to_string(),
            })?;
        if record.sha256.is_empty() {
            return Err(SurfaceServiceError::ArtifactNotFound {
                artifact_id: image_id.to_string(),
            });
        }
        let bytes = store
            .read_blob(session_id, &record.sha256)?
            .ok_or_else(|| SurfaceServiceError::ArtifactNotFound {
                artifact_id: image_id.to_string(),
            })?;
        check_inline_size(bytes.len() as u64)?;
        Ok(SurfaceImage {
            image_id: item.id.clone(),
            mime: item.mime.clone(),
            bytes,
        })
    }

    /// Paged retained command output (`GET …/commands/{id}/output`).
    pub fn command_output(
        &self,
        session_id: &str,
        command_id: &str,
        offset: Option<u64>,
        limit: Option<u64>,
    ) -> Result<CommandOutputPage, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, SurfaceSectionKind::Terminal);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::SectionUnsupported {
                session_id: session_id.to_string(),
                section: SurfaceSectionKind::Terminal,
                capability: capability.as_str().to_string(),
                reason: capability_reason(&snapshot, SurfaceSectionKind::Terminal),
            });
        }
        let terminal =
            snapshot
                .sections
                .terminal
                .as_ref()
                .ok_or_else(|| SurfaceServiceError::NotFound {
                    session_id: session_id.to_string(),
                })?;
        let command = terminal
            .recent_commands
            .iter()
            .find(|command| command.id == command_id)
            .ok_or_else(|| SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            })?;
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            })?;
        let output = store
            .read_command_output(session_id, command_id)?
            .ok_or_else(|| SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            })?;
        let limit = limit
            .unwrap_or(DEFAULT_COMMAND_PAGE_BYTES)
            .clamp(1, MAX_COMMAND_PAGE_BYTES);
        let offset = offset.unwrap_or(0).min(output.total_bytes);
        let total_bytes = output.total_bytes;
        let start = offset.min(output.bytes.len() as u64) as usize;
        let remaining = output.bytes.len().saturating_sub(start);
        let take = remaining.min(limit as usize);
        let slice = &output.bytes[start..start + take];
        let returned_bytes = take as u64;
        let next_offset = offset.saturating_add(returned_bytes);
        // No-progress guard: a truncated/evicted log can have `offset` beyond the
        // retained bytes but below the logical total; returning `hasMore` with an
        // unchanged `nextOffset` would make a paging client loop forever.
        let has_more = returned_bytes > 0 && next_offset < total_bytes;
        let lossy = std::str::from_utf8(slice).is_err();
        Ok(CommandOutputPage {
            command_id: command.id.clone(),
            offset,
            limit,
            total_bytes,
            returned_bytes,
            truncated: output.truncated,
            evicted: output.evicted,
            lossy,
            content: String::from_utf8_lossy(slice).into_owned(),
            next_offset: if has_more { Some(next_offset) } else { None },
            has_more,
        })
    }

    /// Current preview section, or an explicit `previewUnsupported` error.
    pub fn preview(&self, session_id: &str) -> Result<PreviewSection, SurfaceServiceError> {
        let snapshot = self.require_snapshot(session_id)?;
        let adapter = snapshot
            .adapter()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: format!(
                    "snapshot for {session_id} has unknown adapter kind {}",
                    snapshot.adapter_kind
                ),
            })?;
        let capability = surface_capability(adapter, SurfaceSectionKind::Preview);
        if !capability.is_visible() {
            return Err(SurfaceServiceError::PreviewUnsupported {
                session_id: session_id.to_string(),
                reason: capability_reason(&snapshot, SurfaceSectionKind::Preview),
            });
        }
        snapshot
            .sections
            .preview
            .clone()
            .ok_or_else(|| SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            })
    }

    /// Subscribe to surface revision notices (WS pump).
    pub fn subscribe_updates(
        &self,
    ) -> Result<broadcast::Receiver<SurfaceUpdateNotice>, SurfaceServiceError> {
        Ok(self.lock()?.updates.subscribe())
    }

    /// Subscribe to terminal output notices (terminal WS pump).
    pub fn subscribe_terminal(
        &self,
    ) -> Result<broadcast::Receiver<TerminalNotice>, SurfaceServiceError> {
        Ok(self.lock()?.terminal.subscribe())
    }

    // -----------------------------------------------------------------------
    // Ingestion (Phase 2b adapters -> projection + store)
    // -----------------------------------------------------------------------

    /// Apply one section event: project, persist, broadcast.
    pub fn apply_event(&self, event: SurfaceEvent) -> Result<SurfaceUpdate, SurfaceServiceError> {
        let session_id = event.session_id.clone();
        let mut inner = self.lock()?;
        let update = {
            let projection = inner.projections.get_mut(&session_id).ok_or_else(|| {
                SurfaceServiceError::NotFound {
                    session_id: session_id.clone(),
                }
            })?;
            projection.apply(event)?
        };
        let snapshot = inner
            .projections
            .get(&session_id)
            .map(SurfaceProjection::snapshot);
        drop(inner);
        if let (Some(store), Some(snapshot)) = (self.store.as_ref(), snapshot) {
            store.write_snapshot(&snapshot)?;
        }
        if !update.coalesced {
            let inner = self.lock()?;
            let _ = inner.updates.send(SurfaceUpdateNotice {
                session_id: session_id.clone(),
                revision: update.revision,
                section: update.section,
                section_revision: update.section_revision,
            });
        }
        Ok(update)
    }

    /// Apply a batch of adapter ingest items, collecting per-item results so one
    /// bad frame never drops the rest of the batch.
    pub fn ingest(&self, items: Vec<SurfaceIngestItem>) -> Vec<Result<(), SurfaceServiceError>> {
        let mut results = Vec::with_capacity(items.len());
        for item in items {
            let result = match item {
                SurfaceIngestItem::Event(event) => self.apply_event(event).map(|_| ()),
                SurfaceIngestItem::TerminalOutput {
                    session_id,
                    stream_id,
                    chunk,
                } => self
                    .append_terminal(&session_id, &stream_id, &chunk)
                    .map(|_| ()),
                SurfaceIngestItem::CommandOutput {
                    session_id,
                    command_id,
                    chunk,
                } => self.append_command_output(&session_id, &command_id, &chunk),
                SurfaceIngestItem::Artifact {
                    session_id,
                    artifact,
                } => self.put_artifact_content(&session_id, artifact).map(|_| ()),
            };
            results.push(result);
        }
        results
    }

    /// Append terminal bytes to the ring buffer and broadcast the chunk.
    pub fn append_terminal(
        &self,
        session_id: &str,
        stream_id: &str,
        chunk: &[u8],
    ) -> Result<TerminalNotice, SurfaceServiceError> {
        let store = self.require_store()?;
        let appended = store.append_terminal(session_id, stream_id, chunk, &now_rfc3339())?;
        let notice = TerminalNotice {
            session_id: session_id.to_string(),
            stream_id: stream_id.to_string(),
            chunk: chunk.to_vec(),
            total_bytes: appended.total_bytes,
            window_start: appended.window_start,
            truncated: appended.truncated,
        };
        if !chunk.is_empty() {
            let inner = self.lock()?;
            let _ = inner.terminal.send(notice.clone());
        }
        Ok(notice)
    }

    /// Append retained command-log bytes.
    pub fn append_command_output(
        &self,
        session_id: &str,
        command_id: &str,
        chunk: &[u8],
    ) -> Result<(), SurfaceServiceError> {
        let store = self.require_store()?;
        let _ = store.append_command_output(session_id, command_id, chunk, &now_rfc3339())?;
        Ok(())
    }

    /// Store artifact/image bytes (sha256-deduped) + optional diff.
    pub fn put_artifact_content(
        &self,
        session_id: &str,
        blob: SurfaceArtifactBlob,
    ) -> Result<StoredArtifact, SurfaceServiceError> {
        let store = self.require_store()?;
        let record = SurfaceArtifactRecord::new(blob.artifact_id, blob.path, blob.change);
        Ok(store.put_artifact_with_optional_content(
            session_id,
            record,
            blob.content.as_deref(),
            blob.diff.as_deref(),
        )?)
    }

    // -----------------------------------------------------------------------
    // Internals
    // -----------------------------------------------------------------------

    fn require_snapshot(&self, session_id: &str) -> Result<SessionSurface, SurfaceServiceError> {
        self.snapshot(session_id)?
            .ok_or_else(|| SurfaceServiceError::NotFound {
                session_id: session_id.to_string(),
            })
    }

    fn require_store(&self) -> Result<&SurfaceStore, SurfaceServiceError> {
        self.store
            .as_ref()
            .ok_or_else(|| SurfaceServiceError::Internal {
                message: "surface store is not configured for this hub".to_string(),
            })
    }
}

fn capability_reason(snapshot: &SessionSurface, kind: SurfaceSectionKind) -> String {
    snapshot
        .capabilities
        .iter()
        .find(|entry| entry.section == kind)
        .and_then(|entry| entry.reason.clone())
        .unwrap_or_else(|| "not verified for this adapter".to_string())
}

fn find_artifact<'a>(items: &'a [ArtifactItem], artifact_id: &str) -> Option<&'a ArtifactItem> {
    items.iter().find(|item| item.id == artifact_id)
}

fn check_inline_size(bytes: u64) -> Result<(), SurfaceServiceError> {
    if bytes > MAX_INLINE_CONTENT_BYTES {
        return Err(SurfaceServiceError::ContentTooLarge {
            bytes,
            limit: MAX_INLINE_CONTENT_BYTES,
        });
    }
    Ok(())
}

/// Resolve `requested` against the workspace roots; `Ok(None)` when the path is
/// outside every root (traversal attempt). Canonicalizes both sides so `..` and
/// symlinks cannot escape.
fn resolve_in_roots(
    requested: &str,
    roots: &[String],
) -> Result<Option<(PathBuf, PathBuf)>, SurfaceServiceError> {
    let canonical_requested =
        std::fs::canonicalize(requested).map_err(|error| SurfaceServiceError::InvalidRequest {
            message: format!("tree path {requested:?} cannot be resolved: {error}"),
        })?;
    for root in roots {
        let Ok(canonical_root) = std::fs::canonicalize(root) else {
            continue;
        };
        if canonical_requested.starts_with(&canonical_root) {
            return Ok(Some((canonical_root, canonical_requested)));
        }
    }
    Ok(None)
}

/// Depth-bounded, entry-capped directory listing (directories first, name-sorted).
fn collect_tree_entries(
    dir: &Path,
    depth: u8,
    max_entries: usize,
    out: &mut Vec<FileTreeNode>,
    truncated: &mut bool,
) {
    if *truncated || depth == 0 {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(PathBuf, std::fs::FileType)> = read_dir
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            let file_type = entry.file_type().ok()?;
            Some((path, file_type))
        })
        .collect();
    entries.sort_by(|left, right| {
        let left_dir = left.1.is_dir();
        let right_dir = right.1.is_dir();
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.0.file_name().cmp(&right.0.file_name()))
    });
    for (path, file_type) in entries {
        if out.len() >= max_entries {
            *truncated = true;
            return;
        }
        let kind = if file_type.is_dir() {
            "dir"
        } else if file_type.is_symlink() {
            "symlink"
        } else {
            "file"
        };
        let size = if file_type.is_file() {
            std::fs::metadata(&path).ok().map(|metadata| metadata.len())
        } else {
            None
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        out.push(FileTreeNode {
            name,
            path: path.display().to_string(),
            kind: kind.to_string(),
            size,
        });
        // Never follow symlinked directories (cycle/escape safety).
        if file_type.is_dir() {
            collect_tree_entries(&path, depth - 1, max_entries, out, truncated);
        }
        if *truncated {
            return;
        }
    }
}

/// Content type for an artifact path (small, dependency-free map).
fn content_type_for(path: &str) -> &'static str {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "json" => "application/json",
        "txt" | "log" => "text/plain; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "ts" | "tsx" | "jsx" => "text/plain; charset=utf-8",
        "rs" | "py" | "sh" | "toml" | "yaml" | "yml" | "c" | "h" | "cpp" => {
            "text/plain; charset=utf-8"
        }
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "patch" | "diff" => "text/x-diff",
        _ => "application/octet-stream",
    }
}

/// All present section kinds of a snapshot (used by tests + diagnostics).
pub fn present_sections(sections: &SurfaceSections) -> Vec<SurfaceSectionKind> {
    sections.kinds()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_protocol::session_surface::{
        ArtifactsSection, CommandRun, ImageItem, ImagesSection, PlanEntry, PlanSection,
        SurfaceSectionEvent, TerminalSection,
    };
    use tempfile::TempDir;

    fn hub_with_store() -> (TempDir, SurfaceHub) {
        let dir = TempDir::new().expect("tempdir");
        let store = SurfaceStore::open(dir.path()).expect("store");
        (dir, SurfaceHub::with_store(store))
    }

    fn artifacts_event(session_id: &str, item: ArtifactItem) -> SurfaceEvent {
        SurfaceEvent::new(
            session_id,
            SurfaceSectionEvent::Artifacts(ArtifactsSection {
                items: vec![item],
                total_additions: 0,
                total_deletions: 0,
                truncated: false,
                ..ArtifactsSection::default()
            }),
        )
    }

    fn artifact(id: &str) -> ArtifactItem {
        ArtifactItem {
            id: id.to_string(),
            path: "/workspace/notes.md".to_string(),
            change: "modified".to_string(),
            has_diff: true,
            ..ArtifactItem::default()
        }
    }

    #[test]
    fn unknown_session_is_not_found() {
        let hub = SurfaceHub::new();
        assert!(matches!(hub.snapshot("missing"), Ok(None)));
        let error = hub
            .section("missing", SurfaceSectionKind::Plan)
            .unwrap_err();
        assert!(matches!(error, SurfaceServiceError::NotFound { .. }));
    }

    #[test]
    fn opens_session_and_serves_section_honesty() {
        let (_dir, hub) = hub_with_store();
        hub.open_session("sess-1", SurfaceAdapterKind::CursorAcp)
            .expect("open");
        hub.apply_event(SurfaceEvent::new(
            "sess-1",
            SurfaceSectionEvent::Plan(PlanSection {
                entries: vec![PlanEntry {
                    step: "one".to_string(),
                    status: "inProgress".to_string(),
                    ..PlanEntry::default()
                }],
                active: true,
                ..PlanSection::default()
            }),
        ))
        .expect("apply");
        let plan = hub
            .section("sess-1", SurfaceSectionKind::Plan)
            .expect("plan");
        assert_eq!(plan["entries"][0]["step"], "one");
        // Cursor ACP has no git section in the verified matrix.
        let error = hub.section("sess-1", SurfaceSectionKind::Git).unwrap_err();
        match error {
            SurfaceServiceError::SectionUnsupported {
                capability,
                section,
                ..
            } => {
                assert_eq!(section, SurfaceSectionKind::Git);
                assert_eq!(capability, "unsupported");
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn artifact_content_and_diff_are_stored_and_served() {
        let (_dir, hub) = hub_with_store();
        hub.open_session("sess-1", SurfaceAdapterKind::Codex)
            .expect("open");
        hub.apply_event(artifacts_event("sess-1", artifact("art-1")))
            .expect("apply");
        hub.put_artifact_content(
            "sess-1",
            SurfaceArtifactBlob {
                artifact_id: "art-1".to_string(),
                path: "/workspace/notes.md".to_string(),
                change: "modified".to_string(),
                content: Some(b"hello".to_vec()),
                diff: Some("@@ -1 +1 @@\n-old\n+hello\n".to_string()),
            },
        )
        .expect("put artifact");
        let content = hub.content("sess-1", "art-1", false).expect("content");
        assert_eq!(content.bytes, b"hello");
        assert_eq!(content.content_type, "text/markdown; charset=utf-8");
        let diff = hub.content("sess-1", "art-1", true).expect("diff");
        assert!(diff.from_diff);
        assert!(String::from_utf8_lossy(&diff.bytes).contains("+hello"));
    }

    #[test]
    fn terminal_output_round_trips_through_the_store_and_broadcast() {
        let (_dir, hub) = hub_with_store();
        hub.open_session("sess-1", SurfaceAdapterKind::Dsh)
            .expect("open");
        hub.apply_event(SurfaceEvent::new(
            "sess-1",
            SurfaceSectionEvent::Terminal(TerminalSection {
                recent_commands: vec![CommandRun {
                    id: "cmd-1".to_string(),
                    command: "echo hi".to_string(),
                    status: "completed".to_string(),
                    output_preview: "hi".to_string(),
                    output_bytes: 3,
                    ..CommandRun::default()
                }],
                ..TerminalSection::default()
            }),
        ))
        .expect("apply");
        hub.append_terminal("sess-1", "stream-1", b"abc")
            .expect("terminal");
        hub.append_command_output("sess-1", "cmd-1", b"hello")
            .expect("command");
        let page = hub
            .command_output("sess-1", "cmd-1", Some(0), Some(2))
            .expect("page");
        assert_eq!(page.content, "he");
        assert_eq!(page.returned_bytes, 2);
        assert!(page.has_more);
        assert_eq!(page.next_offset, Some(2));
    }

    #[test]
    fn truncated_command_log_does_not_loop_on_a_no_progress_page() {
        let dir = TempDir::new().expect("tempdir");
        let limits = crate::surface_store::SurfaceStoreLimits {
            max_command_output_bytes: 2,
            ..Default::default()
        };
        let store = SurfaceStore::open_with_limits(dir.path(), limits).expect("store");
        let hub = SurfaceHub::with_store(store);
        hub.open_session("sess-1", SurfaceAdapterKind::Dsh)
            .expect("open");
        hub.apply_event(SurfaceEvent::new(
            "sess-1",
            SurfaceSectionEvent::Terminal(TerminalSection {
                recent_commands: vec![CommandRun {
                    id: "cmd-1".to_string(),
                    command: "printf hello".to_string(),
                    status: "completed".to_string(),
                    output_bytes: 5,
                    ..CommandRun::default()
                }],
                ..TerminalSection::default()
            }),
        ))
        .expect("apply");
        hub.append_command_output("sess-1", "cmd-1", b"hello")
            .expect("command");
        // Retained bytes are "he" (cap 2) while totalBytes is 5; an offset past the
        // retained window must not advertise another page.
        let page = hub
            .command_output("sess-1", "cmd-1", Some(4), Some(8))
            .expect("page");
        assert_eq!(page.returned_bytes, 0);
        assert!(!page.has_more);
        assert_eq!(page.next_offset, None);
        assert!(page.truncated);
        // The retained start is still pageable.
        let page = hub
            .command_output("sess-1", "cmd-1", Some(0), Some(1))
            .expect("page");
        assert_eq!(page.content, "h");
        assert!(page.has_more);
    }

    #[test]
    fn images_resolve_through_the_artifact_manifest() {
        let (_dir, hub) = hub_with_store();
        hub.open_session("sess-1", SurfaceAdapterKind::Codex)
            .expect("open");
        hub.apply_event(SurfaceEvent::new(
            "sess-1",
            SurfaceSectionEvent::Images(ImagesSection {
                items: vec![ImageItem {
                    id: "img-1".to_string(),
                    mime: "image/png".to_string(),
                    source: "tool-result".to_string(),
                    content_url: "/api/v1/sessions/sess-1/surface/images/img-1".to_string(),
                    ..ImageItem::default()
                }],
                ..ImagesSection::default()
            }),
        ))
        .expect("apply");
        hub.put_artifact_content(
            "sess-1",
            SurfaceArtifactBlob {
                artifact_id: "img-1".to_string(),
                path: "/workspace/shot.png".to_string(),
                change: "added".to_string(),
                content: Some(b"png-bytes".to_vec()),
                diff: None,
            },
        )
        .expect("put image");
        let image = hub.image("sess-1", "img-1").expect("image");
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.bytes, b"png-bytes");
    }
}
