//! Operator-only tenant collaboration migration with the host maintenance lease.
use crate::{Error, Result, TenantRuntime, maintenance::ExclusiveMaintenanceLease};
use std::path::Path;

impl TenantRuntime {
    pub fn migrate_collaboration_v5_offline(
        &self,
        backup: &Path,
        lease: &ExclusiveMaintenanceLease,
    ) -> Result<()> {
        if !backup.is_absolute() || !lease.valid_for(self) {
            return Err(Error::InvalidPath);
        }
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        pharos_chat::SqliteChatStore::migrate_tenant_v4_to_v5(&path, self.id.as_str(), backup)
            .map_err(|_| Error::UnsupportedDatabase)?;
        if !lease.valid_for(self) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn migrate_collaboration_v4_offline(
        &self,
        backup: &Path,
        lease: &ExclusiveMaintenanceLease,
    ) -> Result<()> {
        if !backup.is_absolute() || !lease.valid_for(self) {
            return Err(Error::InvalidPath);
        }
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        pharos_chat::SqliteChatStore::migrate_tenant_v3_to_v4(&path, self.id.as_str(), backup)
            .map_err(|_| Error::UnsupportedDatabase)?;
        if !lease.valid_for(self) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub fn migrate_collaboration_offline(
        &self,
        backup: &Path,
        lease: &ExclusiveMaintenanceLease,
    ) -> Result<()> {
        if !backup.is_absolute() || !lease.valid_for(self) {
            return Err(Error::InvalidPath);
        }
        // Validate the provisioned tenant before resolving its dedicated chat file.
        self.open_database()?;
        let path = self
            .root
            .join("tenants")
            .join(self.id.as_str())
            .join("collaboration.sqlite3");
        pharos_chat::SqliteChatStore::migrate_tenant_to_v3(&path, self.id.as_str(), backup)
            .map_err(|_| Error::UnsupportedDatabase)?;
        if !lease.valid_for(self) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
