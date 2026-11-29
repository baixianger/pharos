//! Safe staged operator entry: no public connection, SQL or backup receipt.
use super::{
    coordinator::{CoordinatorError, MigrationCoordinator, ProcessStatus},
    entry::start_from_private_config,
};
use std::{fmt, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineMigrationError {
    Invalid,
    Unavailable,
    DuplicateMembers,
    Cancelled,
    UnknownCommit,
}
impl fmt::Display for OfflineMigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid offline migration preflight",
            Self::Unavailable => "offline migration unavailable",
            Self::DuplicateMembers => "duplicate memberships require separate reconciliation",
            Self::Cancelled => "offline migration cancelled before commit",
            Self::UnknownCommit => "migration commit outcome unknown; inspect before retry",
        })
    }
}
impl std::error::Error for OfflineMigrationError {}
impl From<CoordinatorError> for OfflineMigrationError {
    fn from(value: CoordinatorError) -> Self {
        match value {
            CoordinatorError::Invalid => Self::Invalid,
            CoordinatorError::DuplicateMembers => Self::DuplicateMembers,
            CoordinatorError::Cancelled => Self::Cancelled,
            CoordinatorError::Unavailable => Self::Unavailable,
            CoordinatorError::UnknownCommit => Self::UnknownCommit,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineMigrationStatus {
    Running,
    CleanupUnknown,
    Completed,
    Failed,
}
/// Must remain owned until its child has reached terminal status.
#[must_use]
pub struct OfflineIdentityMigration(MigrationCoordinator);
impl OfflineIdentityMigration {
    pub async fn start(config: &Path) -> Result<Self, OfflineMigrationError> {
        start_from_private_config(config)
            .await
            .map(Self)
            .map_err(Into::into)
    }
    pub fn cancellation_handle(&self) -> OfflineMigrationCancellation {
        OfflineMigrationCancellation(self.0.cancellation_handle())
    }
    pub async fn poll(&mut self) -> OfflineMigrationStatus {
        match self.0.poll().await {
            ProcessStatus::Running => OfflineMigrationStatus::Running,
            ProcessStatus::CleanupUnknown => OfflineMigrationStatus::CleanupUnknown,
            ProcessStatus::Completed => OfflineMigrationStatus::Completed,
            ProcessStatus::Failed => OfflineMigrationStatus::Failed,
        }
    }
    pub async fn finalize(&mut self) -> Result<(), OfflineMigrationError> {
        self.0.finalize().await.map_err(Into::into)
    }
}

#[derive(Clone)]
pub struct OfflineMigrationCancellation(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl OfflineMigrationCancellation {
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
