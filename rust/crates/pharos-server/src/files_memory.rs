//! Tenant-bound adapter for Channel files, grants, signed download URLs,
//! Channel memories, and orphan blob GC.

use crate::{Error, Result, TenantRuntime};
use pharos_chat::ChatError;
pub use pharos_chat::blob_store::{BlobError, BlobId, BlobRef, BlobScope, BlobStore, LocalDirBlobStore};
pub use pharos_chat::files_store::{
    ChannelFileRecord, DEFAULT_MAX_FILE_BYTES, DEFAULT_RETENTION_MS, DEFAULT_SIGNED_URL_TTL_MS,
    DEFAULT_TENANT_MAX_FILES, DEFAULT_TENANT_QUOTA_BYTES, DeleteFileResult, DownloadTokenClaims,
    FileGrantee, FileVersionRef, FilesConfig, FilesStore, MembershipResolution,
    SignedDownloadToken, SweepResult, UploadFileRequest, VerifiedFileDownload,
    ensure_files_memory_schema, validate_actor_kind, validate_content_type, validate_file_name,
    validate_id,
};
pub use pharos_chat::memory_store::{ChannelMemoryRecord, ChannelMemoryStore, CreateMemoryRequest};
pub use pharos_chat::s3_blob_store::{S3BlobStore, S3Config, S3HttpRequest, S3HttpResponse, S3Transport, StdHttpTransport};
use pharos_chat::{ChatActor, ChatActorKind, SqliteChatStore};
use std::path::PathBuf;

fn map_err(e: ChatError) -> Error {
    match e {
        ChatError::NotFound(_) | ChatError::MemberNotFound(_) => Error::NotFound,
        ChatError::CapabilityRejected(_) => Error::Conflict, // mapped at HTTP layer via explicit error helper or below
        ChatError::Conflict(_) | ChatError::ReplyConflict(_) => Error::Conflict,
        ChatError::InvalidRequest(_) | ChatError::EmptyReply | ChatError::ReplyTargetMismatch => {
            Error::InvalidPath
        }
        _ => Error::UnsupportedDatabase,
    }
}

#[derive(Debug)]
pub enum FilesMemoryError {
    Invalid(String),
    Denied,
    NotFound,
    Conflict,
    Unavailable,
}

impl From<ChatError> for FilesMemoryError {
    fn from(e: ChatError) -> Self {
        match e {
            ChatError::InvalidRequest(msg) => Self::Invalid(msg),
            ChatError::EmptyReply => Self::Invalid("empty reply".into()),
            ChatError::CapabilityRejected(_) => Self::Denied,
            ChatError::NotFound(_) | ChatError::MemberNotFound(_) => Self::NotFound,
            ChatError::Conflict(_) | ChatError::ReplyConflict(_) => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

impl From<Error> for FilesMemoryError {
    fn from(e: Error) -> Self {
        match e {
            Error::InvalidPath | Error::InvalidTenantId => Self::Invalid("invalid request".into()),
            Error::NotFound => Self::NotFound,
            Error::Conflict => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

impl From<BlobError> for FilesMemoryError {
    fn from(e: BlobError) -> Self {
        match e {
            BlobError::Invalid | BlobError::TooLarge => Self::Invalid(e.to_string()),
            BlobError::NotFound => Self::NotFound,
            _ => Self::Unavailable,
        }
    }
}

pub fn actor_kind_str(kind: ChatActorKind) -> &'static str {
    match kind {
        ChatActorKind::User => "user",
        ChatActorKind::Agent => "agent",
    }
}

impl TenantRuntime {
    pub fn collaboration_db_path(&self) -> PathBuf {
        self.root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3")
    }

    pub fn blobs_dir_path(&self) -> PathBuf {
        self.root
            .join("tenants")
            .join(self.id.as_str())
            .join("blobs")
    }

    pub fn open_blob_store(&self, max_bytes: u64) -> Result<LocalDirBlobStore> {
        self.open_database()?;
        LocalDirBlobStore::open_with_limit(self.blobs_dir_path(), max_bytes)
            .map_err(|_| Error::UnsupportedDatabase)
    }

    fn open_chat_for_files(&self) -> Result<SqliteChatStore> {
        self.open_database()?;
        SqliteChatStore::open_tenant(&self.collaboration_db_path(), self.id.as_str())
            .map_err(map_err)
    }

    fn require_live_channel_member(
        &self,
        chat: &SqliteChatStore,
        actor: &ChatActor,
        channel_id: &str,
    ) -> std::result::Result<(), FilesMemoryError> {
        // Verify channel exists and actor holds active membership via hosted_threads/channels check.
        let channels = chat.hosted_channels(actor)?;
        if !channels.iter().any(|c| c.channel_id == channel_id) {
            return Err(FilesMemoryError::Denied);
        }
        Ok(())
    }

    pub fn upload_channel_file(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        name: &str,
        content_type: &str,
        bytes: &[u8],
        now_ms: i64,
    ) -> std::result::Result<ChannelFileRecord, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let blobs = self.open_blob_store(config.max_file_bytes)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        let kind = actor_kind_str(actor.kind);
        chat.with_files_connection(|conn| {
            store.upload_file(
                conn,
                &blobs,
                UploadFileRequest {
                    tenant_id: &tenant_id,
                    channel_id,
                    name,
                    content_type,
                    bytes,
                    uploader_kind: kind,
                    uploader_id: &actor.actor_id,
                    now_ms,
                },
            )
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn list_channel_files(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
    ) -> std::result::Result<Vec<ChannelFileRecord>, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| store.list_files(conn, &tenant_id, channel_id))
            .map_err(FilesMemoryError::from)
    }

    pub fn list_channel_file_versions(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        file_id: &str,
    ) -> std::result::Result<Vec<ChannelFileRecord>, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            store.list_file_versions(conn, &tenant_id, channel_id, file_id)
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn attach_channel_message_files_and_grants(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        message_id: &str,
        refs: &[FileVersionRef],
        grantees: &[FileGrantee],
        now_ms: i64,
    ) -> std::result::Result<(), FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            store.attach_message_files_and_grants(
                conn, &tenant_id, channel_id, message_id, refs, grantees, now_ms,
            )
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn mint_channel_file_download_token(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        file_id: &str,
        version: Option<i64>,
        now_ms: i64,
        ttl_ms: i64,
    ) -> std::result::Result<SignedDownloadToken, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        let is_member = self.require_live_channel_member(&chat, actor, channel_id).is_ok();
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        let kind = actor_kind_str(actor.kind);
        chat.with_files_connection(|conn| {
            store.mint_download_token(
                conn,
                &tenant_id,
                channel_id,
                file_id,
                version,
                kind,
                &actor.actor_id,
                MembershipResolution::Explicit(is_member),
                now_ms,
                ttl_ms,
            )
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn verify_channel_file_download(
        &self,
        config: &FilesConfig,
        token: &str,
        now_ms: i64,
    ) -> std::result::Result<VerifiedFileDownload, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        let blobs = self.open_blob_store(config.max_file_bytes)?;
        let store = FilesStore::new(config.clone());
        chat.with_files_connection(|conn| {
            store.verify_download_token_and_read(
                conn,
                &blobs,
                token,
                now_ms,
                MembershipResolution::LiveDb,
            )
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn delete_channel_file(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        file_id: &str,
        now_ms: i64,
    ) -> std::result::Result<DeleteFileResult, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            store.delete_file(conn, &tenant_id, channel_id, file_id, now_ms)
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn sweep_channel_orphan_blobs(
        &self,
        config: &FilesConfig,
        channel_id: &str,
        now_ms: i64,
    ) -> std::result::Result<SweepResult, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        let blobs = self.open_blob_store(config.max_file_bytes)?;
        let store = FilesStore::new(config.clone());
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            store.sweep_orphan_blobs(conn, &blobs, &tenant_id, channel_id, now_ms)
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn create_channel_memory(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        req: CreateMemoryRequest,
    ) -> std::result::Result<ChannelMemoryRecord, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let blobs = self.open_blob_store(config.max_file_bytes)?;
        let mem_store = ChannelMemoryStore::new(config.retention_ms);
        chat.with_files_connection(|conn| mem_store.create_memory(conn, &blobs, req))
            .map_err(FilesMemoryError::from)
    }

    pub fn list_channel_memories(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        now_ms: i64,
    ) -> std::result::Result<Vec<ChannelMemoryRecord>, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let mem_store = ChannelMemoryStore::new(config.retention_ms);
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            mem_store.list_memories(conn, &tenant_id, channel_id, now_ms)
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn get_channel_memory(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        memory_id: &str,
        version: Option<i64>,
        now_ms: i64,
    ) -> std::result::Result<ChannelMemoryRecord, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let blobs = self.open_blob_store(config.max_file_bytes)?;
        let mem_store = ChannelMemoryStore::new(config.retention_ms);
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            mem_store.get_memory(conn, &blobs, &tenant_id, channel_id, memory_id, version, now_ms)
        })
        .map_err(FilesMemoryError::from)
    }

    pub fn revoke_channel_memory(
        &self,
        config: &FilesConfig,
        actor: &ChatActor,
        channel_id: &str,
        memory_id: &str,
        now_ms: i64,
    ) -> std::result::Result<usize, FilesMemoryError> {
        let chat = self.open_chat_for_files()?;
        self.require_live_channel_member(&chat, actor, channel_id)?;
        let mem_store = ChannelMemoryStore::new(config.retention_ms);
        let tenant_id = self.id.as_str().to_owned();
        chat.with_files_connection(|conn| {
            mem_store.revoke_memory(conn, &tenant_id, channel_id, memory_id, now_ms)
        })
        .map_err(FilesMemoryError::from)
    }
}
