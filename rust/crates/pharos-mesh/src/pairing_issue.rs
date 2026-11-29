//! Issue from the existing node's verified files and current bound endpoint.
use crate::{IssueInvitationArgs, MeshError, TrustInvitation};
use std::path::Path;

/// This returns a secret-bearing invitation. Owner callers must use private
/// delivery, not logs or command arguments. Address hints grant no authority.
pub fn issue_node_invitation(
    data_dir: &Path,
    endpoint_id: &str,
    address_json: &str,
    requested_roles: Vec<String>,
    lifetime_ms: i64,
) -> Result<TrustInvitation, MeshError> {
    let _lock = crate::lock_identity(data_dir)?;
    crate::pairing_join::recover_locked(data_dir)?;
    crate::pairing_publish::recover_locked(data_dir)?;
    let identity = crate::load_identity(data_dir)?;
    let signing = crate::load_signing_key(data_dir)?;
    let expected = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        signing.verifying_key().as_bytes(),
    );
    let endpoint = crate::pairing_join::local_endpoint(data_dir)?;
    let address: crate::EndpointAddr = serde_json::from_str(address_json)?;
    if identity.signing_public_key_b64 != expected
        || endpoint != endpoint_id
        || address.id.to_string() != endpoint
        || identity.membership_epoch == 0
    {
        return Err(MeshError::Replica(
            "invitation identity or endpoint does not match current node".into(),
        ));
    }
    let store = pharos_replica::AuthorityStore::open_existing(data_dir)
        .map_err(|e| MeshError::Replica(e.to_string()))?;
    let group = store
        .get_trust_group(&identity.trust_group_id)
        .map_err(|e| MeshError::Replica(e.to_string()))?
        .ok_or_else(|| MeshError::Replica("invitation trust group is not persisted".into()))?;
    if u64::try_from(group.membership_epoch).ok() != Some(identity.membership_epoch) {
        return Err(MeshError::Replica(
            "invitation membership epoch differs from persistent authority".into(),
        ));
    }
    crate::issue_invitation(
        &signing,
        IssueInvitationArgs {
            trust_group_id: &identity.trust_group_id,
            membership_epoch: identity.membership_epoch,
            inviter_device_id: &identity.device_id,
            inviter_endpoint_id: &endpoint,
            inviter_address_ticket: address_json,
            inviter_roles: identity.roles,
            requested_roles,
            lifetime_ms,
        },
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, String, String) {
        let root = tempfile::tempdir().unwrap();
        crate::init_node(root.path(), "owner").unwrap();
        let secret = pharos_iroh::SecretKey::generate();
        std::fs::write(root.path().join("iroh-secret.key"), secret.to_bytes()).unwrap();
        let id = secret.public();
        let address = serde_json::to_string(&crate::EndpointAddr::new(id)).unwrap();
        (root, id.to_string(), address)
    }
    #[test]
    fn existing_node_issues_for_its_current_endpoint_only() {
        let (root, id, address) = fixture();
        let before = std::fs::read(root.path().join("node-identity.json")).unwrap();
        let invitation =
            issue_node_invitation(root.path(), &id, &address, vec!["host".into()], 60_000).unwrap();
        assert_eq!(invitation.inviter_endpoint_id, id);
        assert_eq!(invitation.inviter_address_ticket, address);
        assert_eq!(
            std::fs::read(root.path().join("node-identity.json")).unwrap(),
            before
        );
        let wrong = pharos_iroh::SecretKey::generate().public().to_string();
        assert!(
            issue_node_invitation(root.path(), &wrong, &address, vec!["host".into()], 60_000)
                .is_err()
        );
        let wrong_address =
            serde_json::to_string(&crate::EndpointAddr::new(wrong.parse().unwrap())).unwrap();
        assert!(
            issue_node_invitation(
                root.path(),
                &id,
                &wrong_address,
                vec!["host".into()],
                60_000
            )
            .is_err()
        );
    }
    #[test]
    fn mismatched_signing_key_or_persisted_epoch_cannot_issue() {
        let (root, id, address) = fixture();
        let identity = crate::load_identity(root.path()).unwrap();
        let key = std::fs::read(root.path().join("signing.key")).unwrap();
        std::fs::write(root.path().join("signing.key"), [42; 32]).unwrap();
        assert!(
            issue_node_invitation(root.path(), &id, &address, vec!["host".into()], 60_000).is_err()
        );
        std::fs::write(root.path().join("signing.key"), key).unwrap();
        let store = pharos_replica::ReplicaStore::open_mesh_dir(root.path()).unwrap();
        store
            .upsert_trust_group(&identity.trust_group_id, 2, "{}")
            .unwrap();
        assert!(
            issue_node_invitation(root.path(), &id, &address, vec!["host".into()], 60_000).is_err()
        );
    }
    #[test]
    fn noncontroller_or_invalid_roles_and_lifetime_cannot_issue() {
        let (root, id, address) = fixture();
        for roles in [vec![], vec!["".into()]] {
            assert!(issue_node_invitation(root.path(), &id, &address, roles, 60_000).is_err());
        }
        assert!(issue_node_invitation(root.path(), &id, &address, vec!["host".into()], 0).is_err());
        let mut identity = crate::load_identity(root.path()).unwrap();
        identity.roles = vec!["host".into()];
        std::fs::write(
            root.path().join("node-identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();
        assert!(
            issue_node_invitation(root.path(), &id, &address, vec!["host".into()], 60_000).is_err()
        );
    }
    #[test]
    fn contact_update_preserves_authority_and_refuses_missing_or_changed_peers() {
        let (root, _, _) = fixture();
        let endpoint = pharos_iroh::SecretKey::generate().public();
        let peer = crate::MeshPeerRecord {
            device_id: "remote-owner".into(),
            endpoint_id: endpoint.to_string(),
            display_name: "retained display".into(),
            roles: vec!["host".into(), "replica".into()],
            endpoint_addr_json: None,
            tcp_address: None,
        };
        let dial = crate::PeerDial {
            endpoint_id: endpoint,
            addr: Some(crate::EndpointAddr::new(endpoint)),
            tcp_address: Some(crate::TcpPeerAddress {
                host: "127.0.0.1".into(),
                port: 12345,
            }),
        };
        assert!(
            crate::update_peer_contact(root.path(), &peer.device_id, &peer.roles, &dial).is_err()
        );
        assert!(!root.path().join("peers.json").exists());
        crate::save_peer(root.path(), &peer).unwrap();
        crate::update_peer_contact(root.path(), &peer.device_id, &peer.roles, &dial).unwrap();
        let updated = crate::load_peers(root.path()).unwrap().remove(0);
        assert_eq!(updated.roles, peer.roles);
        assert_eq!(updated.display_name, peer.display_name);
        assert_eq!(updated.tcp_address, dial.tcp_address);
        let before = std::fs::read(root.path().join("peers.json")).unwrap();
        assert!(
            crate::update_peer_contact(root.path(), &peer.device_id, &["controller".into()], &dial)
                .is_err()
        );
        let mut changed = dial;
        changed.endpoint_id = pharos_iroh::SecretKey::generate().public();
        assert!(
            crate::update_peer_contact(root.path(), &peer.device_id, &peer.roles, &changed)
                .is_err()
        );
        assert_eq!(
            std::fs::read(root.path().join("peers.json")).unwrap(),
            before
        );
    }
}
