//! Per-user defaults in the tenant database, independent of channel/model scope.
use super::Coordinator;
use crate::{Error, Result};
use rusqlite::{params, OptionalExtension};

pub const DEFAULT_CONTEXT_COMPRESSION_PERCENT: u8 = 85;

// Separate extension namespace, like pharos_sa_skill_versions: does not alter
// the strict Coordinator v3 journal schema or require an offline migration.
const TABLE: &str = "CREATE TABLE IF NOT EXISTS pharos_sa_user_settings(\
 principal TEXT PRIMARY KEY NOT NULL, context_compression_percent INTEGER NOT NULL \
 CHECK(context_compression_percent BETWEEN 1 AND 100)) STRICT";

impl Coordinator {
    /// The caller authenticates the principal; tenant isolation is provided by
    /// this Coordinator's database. Preferences survive membership renewal.
    pub fn context_compression_percent(&self, principal: &str) -> Result<u8> {
        if principal.is_empty() {
            return Err(Error::InvalidPath);
        }
        self.db.execute_batch(TABLE)?;
        let value: Option<u8> = self.db.query_row(
            "SELECT context_compression_percent FROM pharos_sa_user_settings WHERE principal=?1",
            [principal], |row| row.get(0),
        ).optional()?;
        Ok(value.unwrap_or(DEFAULT_CONTEXT_COMPRESSION_PERCENT))
    }

    /// None resets the preference to the server default. Only 1–100 inclusive
    /// are valid; this setting is a trigger threshold, not a summary size.
    pub fn set_context_compression_percent(
        &self,
        principal: &str,
        percent: Option<u8>,
    ) -> Result<u8> {
        if principal.is_empty() || percent.is_some_and(|value| !(1..=100).contains(&value)) {
            return Err(Error::InvalidPath);
        }
        self.db.execute_batch(TABLE)?;
        match percent {
            Some(value) => {
                self.db.execute(
                "INSERT INTO pharos_sa_user_settings(principal,context_compression_percent) VALUES(?1,?2) ON CONFLICT(principal) DO UPDATE SET context_compression_percent=excluded.context_compression_percent",
                params![principal, value],
            )?;
            }
            None => {
                self.db.execute(
                    "DELETE FROM pharos_sa_user_settings WHERE principal=?1",
                    [principal],
                )?;
            }
        }
        Ok(percent.unwrap_or(DEFAULT_CONTEXT_COMPRESSION_PERCENT))
    }
}
