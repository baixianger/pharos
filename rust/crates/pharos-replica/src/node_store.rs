//! Independent Node authority store and explicit, offline legacy snapshot import.
//! This is not wired into the runtime: cutover requires a separate writer fence.
use crate::{DeviceIdentityRow, ReplicaStoreError, TrustGroupRow};
use pharos_store_schema::tables;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};

const TABLES: [&str; 5] = [
    "trust_groups",
    "device_identity",
    "pairing_receipts",
    "pairing_joins",
    "pairing_publications",
];
fn install_node_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE trust_groups (id TEXT PRIMARY KEY NOT NULL, membership_epoch INTEGER NOT NULL DEFAULT 0, meta_json TEXT NOT NULL DEFAULT '{}'); CREATE TABLE device_identity (device_id TEXT PRIMARY KEY NOT NULL, public_key_pem TEXT NOT NULL, meta_json TEXT NOT NULL DEFAULT '{}');")?;
    conn.execute_batch(pharos_store_schema::PAIRING_RECEIPTS_DDL)?;
    conn.execute_batch("CREATE TABLE node_store_meta (singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL, imported INTEGER NOT NULL CHECK(imported IN (0,1))); INSERT INTO node_store_meta VALUES (1,1,0);")
}

fn objects(
    conn: &Connection,
    schema: &str,
    table: Option<&str>,
) -> rusqlite::Result<Vec<(String, String, String, Option<String>)>> {
    conn.prepare(&format!("SELECT type,name,tbl_name,sql FROM {schema}.sqlite_master WHERE name NOT LIKE 'sqlite_%' AND (?1 IS NULL OR tbl_name=?1) ORDER BY type,name"))?
        .query_map([table], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect()
}

pub struct NodeStore {
    conn: Connection,
    path: PathBuf,
}
impl NodeStore {
    /// Open a dedicated file; existing unrecognized databases are rejected.
    pub fn open(path: &Path) -> Result<Self, ReplicaStoreError> {
        if let Some(parent) = path.parent() {
            let mut dirs = std::fs::DirBuilder::new();
            dirs.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                dirs.mode(0o700);
            }
            dirs.create(parent)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let fresh = match options.open(path) {
            Ok(file) => {
                file.sync_all()?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error.into()),
        };
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Err(ReplicaStoreError::Schema(
                "node authority path must be a regular file".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(ReplicaStoreError::Schema(
                    "node authority file must be private".into(),
                ));
            }
        }
        let mut conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let object_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )?;
        if object_count == 0 {
            if !fresh {
                return Err(ReplicaStoreError::Schema(
                    "existing empty node authority requires explicit recovery".into(),
                ));
            }
            install_node_schema(&tx)?;
        } else {
            let version: i64 = tx.query_row(
                "SELECT version FROM node_store_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            if version != 1 {
                return Err(ReplicaStoreError::Schema(
                    "unsupported node store version".into(),
                ));
            }
        }
        let expected = Connection::open_in_memory()?;
        install_node_schema(&expected)?;
        if objects(&tx, "main", None)? != objects(&expected, "main", None)? {
            return Err(ReplicaStoreError::Schema(
                "unrecognized node store schema".into(),
            ));
        }
        let meta_rows: i64 =
            tx.query_row("SELECT COUNT(*) FROM node_store_meta", [], |r| r.get(0))?;
        if meta_rows != 1 {
            return Err(ReplicaStoreError::Schema(
                "invalid node store metadata".into(),
            ));
        }
        tx.commit()?;
        Ok(Self {
            conn,
            path: path.to_owned(),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copy one consistent v3 snapshot into an empty Node store. This does not
    /// fence old writers or activate the copy; caller must arrange offline cutover.
    /// A previously imported target cannot be refreshed or merged implicitly.
    pub fn import_legacy_snapshot(&mut self, legacy: &Path) -> Result<(), ReplicaStoreError> {
        let source = std::fs::canonicalize(legacy)?;
        if source == std::fs::canonicalize(&self.path)? {
            return Err(ReplicaStoreError::Schema(
                "source and target are identical".into(),
            ));
        }
        let mut uri = url::Url::from_file_path(&source).map_err(|_| {
            ReplicaStoreError::Schema("legacy snapshot needs an absolute file path".into())
        })?;
        uri.query_pairs_mut().append_pair("mode", "ro");
        self.conn
            .execute("ATTACH DATABASE ?1 AS legacy", [uri.as_str()])?;
        let result = (|| -> Result<(), ReplicaStoreError> {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let imported: i64 = tx.query_row(
                "SELECT imported FROM node_store_meta WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            if imported != 0 {
                return Err(ReplicaStoreError::Schema(
                    "legacy snapshot already imported; explicit recovery required".into(),
                ));
            }
            let version: (i64, String) = tx.query_row("SELECT schema_version,contracts_version FROM legacy.chat_schema_meta WHERE singleton=1", [], |r| Ok((r.get(0)?,r.get(1)?)))?;
            let migration: i64 = tx.query_row(
                "SELECT COALESCE(MAX(version),0) FROM legacy.schema_migrations",
                [],
                |r| r.get(0),
            )?;
            if version != (3, "0.2.0".into()) || migration != 3 {
                return Err(ReplicaStoreError::Schema("unknown legacy schema".into()));
            }
            let mut reference = Connection::open_in_memory()?;
            pharos_store_schema::migrate_chat_v3(&mut reference)?;
            for table in TABLES {
                let expected = objects(&reference, "main", Some(table))?;
                if expected.is_empty() || expected != objects(&tx, "legacy", Some(table))? {
                    return Err(ReplicaStoreError::Schema(format!(
                        "unrecognized legacy schema for {table}"
                    )));
                }
                let columns = |schema: &str| -> rusqlite::Result<Vec<(String, String, i64, i64)>> {
                    tx.prepare(&format!("PRAGMA {schema}.table_info({table})"))?
                        .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(3)?, r.get(5)?)))?
                        .collect()
                };
                if columns("main")? != columns("legacy")? {
                    return Err(ReplicaStoreError::Schema(format!(
                        "unknown legacy table {table}"
                    )));
                }
                let count: i64 =
                    tx.query_row(&format!("SELECT COUNT(*) FROM main.{table}"), [], |r| {
                        r.get(0)
                    })?;
                if count != 0 {
                    return Err(ReplicaStoreError::Schema("node target is not empty".into()));
                }
                tx.execute_batch(&format!(
                    "INSERT INTO main.{table} SELECT * FROM legacy.{table};"
                ))?;
            }
            let orphan: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pairing_publications p WHERE NOT EXISTS(SELECT 1 FROM pairing_receipts r WHERE r.issuer_device_id=p.issuer_device_id AND r.invitation_sha256=p.invitation_sha256))", [], |r| r.get(0))?;
            if orphan {
                return Err(ReplicaStoreError::Schema(
                    "pairing publication lacks receipt".into(),
                ));
            }
            if tx.prepare("PRAGMA main.foreign_key_check")?.exists([])? {
                return Err(ReplicaStoreError::Schema(
                    "import violates foreign keys".into(),
                ));
            }
            tx.execute(
                "UPDATE node_store_meta SET imported=1 WHERE singleton=1",
                [],
            )?;
            tx.commit()?;
            Ok(())
        })();
        let detached = self.conn.execute_batch("DETACH DATABASE legacy");
        result?;
        detached?;
        Ok(())
    }
    /// Storage boundary for already verified signed pairing claims. This does
    /// not activate a peer route or replace the owning trust-group identity.
    pub fn record_pairing(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        crate::pairing_receipts::record(&self.conn, registration, observed_at_ms, None)
    }

    pub fn pairing_receipt_for_invitation(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingReceipt>, ReplicaStoreError> {
        crate::pairing_receipts::for_invitation(&self.conn, issuer, digest)
    }

    /// Mesh-verified public configuration plan, atomic with a fresh receipt/key pin.
    pub fn record_pairing_publication(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
        plan_json: &str,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        crate::pairing_receipts::record(&self.conn, registration, observed_at_ms, Some(plan_json))
    }

    pub fn pairing_publications(
        &self,
        pending_only: bool,
    ) -> Result<Vec<crate::PairingPublication>, ReplicaStoreError> {
        crate::pairing_receipts::publications(&self.conn, pending_only)
    }

    pub fn complete_pairing_publication(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<(), ReplicaStoreError> {
        crate::pairing_receipts::complete_publication(&self.conn, issuer, digest)
    }

    pub fn pairing_join(
        &self,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        crate::pairing_joins::get(&self.conn, digest)
    }

    pub fn pending_pairing_join(
        &self,
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        crate::pairing_joins::pending(&self.conn)
    }

    pub fn prepare_pairing_join(
        &self,
        claim: &crate::PairingJoinRegistration,
    ) -> Result<(), ReplicaStoreError> {
        crate::pairing_joins::prepare(&self.conn, claim)
    }

    pub fn complete_pairing_join(&self, digest: &[u8; 32]) -> Result<(), ReplicaStoreError> {
        crate::pairing_joins::complete(&self.conn, digest)
    }

    pub fn upsert_trust_group(
        &self,
        id: &str,
        membership_epoch: i64,
        meta_json: &str,
    ) -> Result<(), ReplicaStoreError> {
        self.conn.execute(
            &format!(
                "INSERT INTO {}(id, membership_epoch, meta_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET membership_epoch=excluded.membership_epoch,
                 meta_json=excluded.meta_json",
                tables::TRUST_GROUPS
            ),
            params![id, membership_epoch, meta_json],
        )?;
        Ok(())
    }

    pub fn get_trust_group(&self, id: &str) -> Result<Option<TrustGroupRow>, ReplicaStoreError> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT id, membership_epoch, meta_json FROM {} WHERE id = ?1",
                    tables::TRUST_GROUPS
                ),
                params![id],
                |r| {
                    Ok(TrustGroupRow {
                        id: r.get(0)?,
                        membership_epoch: r.get(1)?,
                        meta_json: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Register the first key or update metadata under that same pinned key.
    /// Identity recovery/key rotation must never be disguised as an upsert.
    pub fn pin_device_identity(
        &self,
        device_id: &str,
        public_key_pem: &str,
        meta_json: &str,
    ) -> Result<(), ReplicaStoreError> {
        if device_id.trim().is_empty() || public_key_pem.trim().is_empty() {
            return Err(ReplicaStoreError::Schema(
                "device identity and public key must not be blank".into(),
            ));
        }
        // One conditional write, rather than a racy read-then-replace. On a
        // key mismatch neither the key nor metadata changes.
        let changed = self.conn.execute(
            &format!(
                "INSERT INTO {}(device_id, public_key_pem, meta_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(device_id) DO UPDATE SET meta_json=excluded.meta_json
                 WHERE public_key_pem=excluded.public_key_pem",
                tables::DEVICE_IDENTITY
            ),
            params![device_id, public_key_pem, meta_json],
        )?;
        if changed != 1 {
            return Err(ReplicaStoreError::Schema(
                "device public key does not match its pinned identity; explicit recovery required"
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn list_device_identities(&self) -> Result<Vec<DeviceIdentityRow>, ReplicaStoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT device_id, public_key_pem, meta_json FROM {} ORDER BY device_id",
            tables::DEVICE_IDENTITY
        ))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DeviceIdentityRow {
                    device_id: r.get(0)?,
                    public_key_pem: r.get(1)?,
                    meta_json: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PairingRegistration, ReplicaStore};

    fn claim() -> PairingRegistration {
        PairingRegistration {
            issuer_device_id: "issuer".into(),
            issuer_public_key_b64: "issuer-key".into(),
            trust_group_id: "group".into(),
            membership_epoch: 4,
            nonce_sha256: [1; 32],
            invitation_sha256: [2; 32],
            acceptance_sha256: [3; 32],
            peer: DeviceIdentityRow {
                device_id: "peer".into(),
                public_key_pem: "peer-key".into(),
                meta_json: "{}".into(),
            },
            peer_endpoint_id: "endpoint".into(),
            issued_at_ms: 1,
            expires_at_ms: 100,
            accepted_at_ms: 2,
        }
    }
    fn fixture(root: &Path) -> std::path::PathBuf {
        let legacy = ReplicaStore::open_mesh_dir(root).unwrap();
        legacy.upsert_trust_group("group", 4, "{}").unwrap();
        legacy
            .pin_device_identity("issuer", "issuer-key", "{\"roles\":[\"controller\"]}")
            .unwrap();
        legacy
            .record_pairing_publication(&claim(), 10, "{\"public\":true}")
            .unwrap();
        let path = legacy.path().to_owned();
        drop(legacy);
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO channels(id,title,created_at,deleted) VALUES ('channel-1','Historic',1,0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pairing_joins VALUES (?1,'issuer',?2,'pending')",
            rusqlite::params![&[4u8; 32][..], r#"{"resume":true}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_legacy_channel_map VALUES ('historic','channel-1')",
            [],
        )
        .unwrap();
        path
    }
    #[test]
    fn snapshot_preserves_authority_replay_and_old_chat_map_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let source = fixture(dir.path());
        let target = dir.path().join("node.sqlite3");
        let mut node = NodeStore::open(&target).unwrap();
        node.import_legacy_snapshot(&source).unwrap();
        assert_eq!(
            node.get_trust_group("group")
                .unwrap()
                .unwrap()
                .membership_epoch,
            4
        );
        assert_eq!(node.list_device_identities().unwrap().len(), 2);
        assert_eq!(node.pairing_publications(true).unwrap().len(), 1);
        assert!(!node.pending_pairing_join().unwrap().unwrap().complete);
        assert!(
            node.record_pairing_publication(&claim(), 101, "{\"changed\":true}")
                .unwrap()
                .replayed
        );
        assert_eq!(
            node.pairing_publications(true).unwrap()[0].plan_json,
            "{\"public\":true}"
        );
        let chat_tables: i64 = node.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND (name LIKE 'chat_%' OR name IN ('channels','messages','rooms'))", [], |r| r.get(0)).unwrap();
        assert_eq!(chat_tables, 0);
        drop(node);
        let mut node = NodeStore::open(&target).unwrap();
        assert_eq!(node.pairing_publications(true).unwrap().len(), 1);
        assert!(node.import_legacy_snapshot(&source).is_err());
        let legacy =
            Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        assert_eq!(
            legacy
                .query_row(
                    "SELECT channel_id FROM chat_legacy_channel_map WHERE legacy_name='historic'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "channel-1"
        );
    }
    #[test]
    fn snapshot_path_with_unicode_spaces_and_uri_metacharacters_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let source = dir.path().join("snapshot 测试 #%.sqlite3");
        std::fs::rename(original, &source).unwrap();
        let before = std::fs::read(&source).unwrap();
        let mut node = NodeStore::open(&dir.path().join("node.sqlite3")).unwrap();
        node.import_legacy_snapshot(&source).unwrap();
        assert_eq!(
            node.get_trust_group("group")
                .unwrap()
                .unwrap()
                .membership_epoch,
            4
        );
        assert_eq!(std::fs::read(source).unwrap(), before);
    }
    #[test]
    fn failure_and_conflict_roll_back_every_imported_row() {
        let dir = tempfile::tempdir().unwrap();
        let source = fixture(dir.path());
        let mut node = NodeStore::open(&dir.path().join("node.sqlite3")).unwrap();
        node.conn.execute_batch("CREATE TRIGGER reject_receipt BEFORE INSERT ON pairing_receipts BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        assert!(node.import_legacy_snapshot(&source).is_err());
        assert!(node.get_trust_group("group").unwrap().is_none());
        assert!(node.list_device_identities().unwrap().is_empty());
        node.conn
            .execute_batch("DROP TRIGGER reject_receipt")
            .unwrap();
        node.import_legacy_snapshot(&source).unwrap();
        assert_eq!(
            node.get_trust_group("group")
                .unwrap()
                .unwrap()
                .membership_epoch,
            4
        );
        let mut node = NodeStore::open(&dir.path().join("conflict.sqlite3")).unwrap();
        node.pin_device_identity("issuer", "different-key", "{}")
            .unwrap();
        assert!(node.import_legacy_snapshot(&source).is_err());
        assert!(node.get_trust_group("group").unwrap().is_none());
        assert_eq!(
            node.list_device_identities().unwrap()[0].public_key_pem,
            "different-key"
        );
    }
    #[test]
    fn unknown_source_and_same_file_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("node.sqlite3");
        let mut node = NodeStore::open(&target).unwrap();
        let unknown = dir.path().join("unknown.sqlite3");
        drop(Connection::open(&unknown).unwrap());
        assert!(node.import_legacy_snapshot(&unknown).is_err());
        assert!(node.import_legacy_snapshot(&target).is_err());
        assert!(node.list_device_identities().unwrap().is_empty());
    }
    #[test]
    fn forged_source_constraints_and_forged_node_schema_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let source = fixture(dir.path());
        let conn = Connection::open(&source).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER suspicious AFTER INSERT ON device_identity BEGIN SELECT 1; END;",
        )
        .unwrap();
        drop(conn);
        let target = dir.path().join("node.sqlite3");
        let mut node = NodeStore::open(&target).unwrap();
        assert!(node.import_legacy_snapshot(&source).is_err());
        assert!(node.list_device_identities().unwrap().is_empty());
        drop(node);
        let conn = Connection::open(&target).unwrap();
        conn.execute_batch("CREATE TABLE chat_fake (id TEXT);")
            .unwrap();
        drop(conn);
        assert!(NodeStore::open(&target).is_err());
    }
}
