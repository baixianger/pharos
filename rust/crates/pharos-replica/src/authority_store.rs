//! Shared authority operations on the two real persistent stores.
use crate::{NodeStore, ReplicaStore, ReplicaStoreError};
use std::path::Path;

pub const NODE_CONFIGURATION_FENCE: &str = "node-configuration.lock";
pub const NODE_AUTHORITY_DB: &str = "node-authority.sqlite3";
pub const NODE_MODE_MARKER: &str = "node-control.mode";
pub const NODE_MODE_CONTENT: &[u8] = b"pharos-node-control-v1\n";
/// Treat dangling links as existing material, never as a fresh root.
pub fn authority_material_exists(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub enum AuthorityStore {
    Legacy(ReplicaStore),
    Node(NodeStore),
}
impl AuthorityStore {
    /// Existing roots only. A node marker always selects node authority.
    pub fn open_existing(root: &Path) -> Result<Self, ReplicaStoreError> {
        let node = root.join(NODE_AUTHORITY_DB);
        let legacy = root.join("replica.sqlite3");
        let marker = root.join(NODE_MODE_MARKER);
        if authority_material_exists(&node)? || authority_material_exists(&marker)? {
            if !std::fs::symlink_metadata(&marker)?.file_type().is_file()
                || std::fs::read(&marker)? != NODE_MODE_CONTENT
                || !authority_material_exists(&node)?
            {
                return Err(ReplicaStoreError::Schema(
                    "node mode marker or authority is invalid".into(),
                ));
            }
            if authority_material_exists(&legacy)? || authority_material_exists(&root.join("mesh"))?
            {
                return Err(ReplicaStoreError::Schema(
                    "mixed authority roots require explicit reconciliation".into(),
                ));
            }
            Ok(Self::Node(NodeStore::open(&node)?))
        } else if legacy.try_exists()? {
            Ok(Self::Legacy(ReplicaStore::open_mesh_dir(root)?))
        } else {
            Err(ReplicaStoreError::Schema(
                "authority store is missing".into(),
            ))
        }
    }
    pub fn record_pairing(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.record_pairing(registration, observed_at_ms),
            Self::Node(s) => s.record_pairing(registration, observed_at_ms),
        }
    }
    pub fn pairing_receipt_for_invitation(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingReceipt>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.pairing_receipt_for_invitation(issuer, digest),
            Self::Node(s) => s.pairing_receipt_for_invitation(issuer, digest),
        }
    }
    pub fn record_pairing_publication(
        &self,
        registration: &crate::PairingRegistration,
        observed_at_ms: i64,
        plan_json: &str,
    ) -> Result<crate::PairingReceipt, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => {
                s.record_pairing_publication(registration, observed_at_ms, plan_json)
            }
            Self::Node(s) => s.record_pairing_publication(registration, observed_at_ms, plan_json),
        }
    }
    pub fn pairing_publications(
        &self,
        pending_only: bool,
    ) -> Result<Vec<crate::PairingPublication>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.pairing_publications(pending_only),
            Self::Node(s) => s.pairing_publications(pending_only),
        }
    }
    pub fn complete_pairing_publication(
        &self,
        issuer: &str,
        digest: &[u8; 32],
    ) -> Result<(), ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.complete_pairing_publication(issuer, digest),
            Self::Node(s) => s.complete_pairing_publication(issuer, digest),
        }
    }
    pub fn pairing_join(
        &self,
        digest: &[u8; 32],
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.pairing_join(digest),
            Self::Node(s) => s.pairing_join(digest),
        }
    }
    pub fn pending_pairing_join(
        &self,
    ) -> Result<Option<crate::PairingJoinRecord>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.pending_pairing_join(),
            Self::Node(s) => s.pending_pairing_join(),
        }
    }
    pub fn prepare_pairing_join(
        &self,
        claim: &crate::PairingJoinRegistration,
    ) -> Result<(), ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.prepare_pairing_join(claim),
            Self::Node(s) => s.prepare_pairing_join(claim),
        }
    }
    pub fn complete_pairing_join(&self, digest: &[u8; 32]) -> Result<(), ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.complete_pairing_join(digest),
            Self::Node(s) => s.complete_pairing_join(digest),
        }
    }
    pub fn upsert_trust_group(
        &self,
        id: &str,
        epoch: i64,
        meta: &str,
    ) -> Result<(), ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.upsert_trust_group(id, epoch, meta),
            Self::Node(s) => s.upsert_trust_group(id, epoch, meta),
        }
    }
    pub fn get_trust_group(
        &self,
        id: &str,
    ) -> Result<Option<crate::TrustGroupRow>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.get_trust_group(id),
            Self::Node(s) => s.get_trust_group(id),
        }
    }
    pub fn pin_device_identity(
        &self,
        id: &str,
        key: &str,
        meta: &str,
    ) -> Result<(), ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.pin_device_identity(id, key, meta),
            Self::Node(s) => s.pin_device_identity(id, key, meta),
        }
    }
    pub fn list_device_identities(
        &self,
    ) -> Result<Vec<crate::DeviceIdentityRow>, ReplicaStoreError> {
        match self {
            Self::Legacy(s) => s.list_device_identities(),
            Self::Node(s) => s.list_device_identities(),
        }
    }
}
