//! Issuer redemption and restart-safe publication into the existing directory.
use std::path::Path;

use base64::Engine;
use pharos_replica::{AuthorityStore, PairingReceipt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{MeshError, MeshNodeIdentity, MeshPeerRecord, TrustAcceptance, TrustInvitation};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationPlan {
    version: u32,
    identity: String,
    previous_peers: Option<String>,
    peers: String,
    local_endpoint_id: String,
    acceptance: TrustAcceptance,
}
fn invalid(reason: &str) -> MeshError {
    MeshError::Replica(reason.into())
}
fn storage(error: pharos_replica::ReplicaStoreError) -> MeshError {
    MeshError::Replica(error.to_string())
}

/// Redeem on an existing issuer and durably publish its peer directory. This
/// does not promise activation of an already running daemon's route handlers.
pub fn publish_acceptance(
    data_dir: &Path,
    invitation: &TrustInvitation,
    acceptance: &TrustAcceptance,
) -> Result<PairingReceipt, MeshError> {
    publish_with_checkpoint(data_dir, invitation, acceptance, &mut |_| {})
}

fn publish_with_checkpoint(
    data_dir: &Path,
    invitation: &TrustInvitation,
    acceptance: &TrustAcceptance,
    checkpoint: &mut dyn FnMut(&str),
) -> Result<PairingReceipt, MeshError> {
    let _lock = crate::lock_identity(data_dir)?;
    crate::pairing_join::recover_locked(data_dir)?;
    recover_locked(data_dir)?;
    let identity_json = crate::pairing_join::snapshot(data_dir, "node-identity.json")?
        .ok_or_else(|| invalid("pairing publication requires an existing node"))?;
    let identity: MeshNodeIdentity = serde_json::from_str(&identity_json)?;
    let signing = crate::load_signing_key(data_dir)?;
    if base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().as_bytes())
        != identity.signing_public_key_b64
    {
        return Err(invalid("pairing issuer signing identity changed"));
    }
    let endpoint = crate::pairing_join::local_endpoint(data_dir)?;
    if acceptance.accepter_endpoint_id == endpoint {
        return Err(invalid("pairing peer cannot own local transport endpoint"));
    }
    let claim =
        crate::pairing::verified_registration(&identity, &endpoint, invitation, acceptance)?;
    let store = AuthorityStore::open_existing(data_dir).map_err(storage)?;
    let old = store
        .pairing_publications(false)
        .map_err(storage)?
        .into_iter()
        .find(|p| {
            p.issuer_device_id == identity.device_id
                && p.invitation_sha256 == claim.invitation_sha256
        });
    if old.is_some() {
        // Exact completed replay reads the receipt, never restores old files or roles.
        return store
            .record_pairing(&claim, crate::pairing::now_ms())
            .map_err(storage);
    }
    let previous_peers = crate::pairing_join::snapshot(data_dir, "peers.json")?;
    let mut peers: Vec<MeshPeerRecord> = previous_peers
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let mut owners = std::collections::BTreeSet::new();
    let mut endpoints = std::collections::BTreeSet::new();
    for peer in &peers {
        let canonical = crate::validate_peer_record(peer)?;
        if peer.device_id == identity.device_id
            || canonical == endpoint
            || !owners.insert(peer.device_id.clone())
            || !endpoints.insert(canonical.clone())
            || (peer.device_id == acceptance.accepter_device_id
                && canonical != acceptance.accepter_endpoint_id)
            || (peer.device_id != acceptance.accepter_device_id
                && canonical == acceptance.accepter_endpoint_id)
        {
            return Err(invalid(
                "pairing publication conflicts with registered directory",
            ));
        }
    }
    // Acceptance does not sign addresses; preserve existing validated addresses
    // for this endpoint, otherwise use endpoint-only Iroh discovery.
    let mut peer = peers
        .iter()
        .find(|p| p.device_id == acceptance.accepter_device_id)
        .cloned()
        .unwrap_or(MeshPeerRecord {
            device_id: acceptance.accepter_device_id.clone(),
            endpoint_id: acceptance.accepter_endpoint_id.clone(),
            display_name: acceptance.accepter_device_id.clone(),
            roles: vec![],
            endpoint_addr_json: None,
            tcp_address: None,
        });
    peer.roles = acceptance.accepter_roles.clone();
    crate::validate_peer_record(&peer)?;
    peers.retain(|p| p.device_id != peer.device_id);
    peers.push(peer);
    let plan = PublicationPlan {
        version: 1,
        identity: identity_json,
        previous_peers,
        peers: serde_json::to_string_pretty(&peers)?,
        local_endpoint_id: endpoint,
        acceptance: acceptance.clone(),
    };
    let receipt = store
        .record_pairing_publication(
            &claim,
            crate::pairing::now_ms(),
            &serde_json::to_string(&plan)?,
        )
        .map_err(storage)?;
    if receipt.replayed {
        // An old primitive-only receipt has no plan. Replaying it must not
        // manufacture authority or silently activate a previously removed peer.
        return Err(invalid(
            "existing pairing receipt has no publication plan; explicit recovery required",
        ));
    }
    checkpoint("prepared");
    publish(
        data_dir,
        &store,
        &claim.invitation_sha256,
        &plan,
        checkpoint,
    )?;
    Ok(receipt)
}

pub(crate) fn recover_locked(data_dir: &Path) -> Result<(), MeshError> {
    if !data_dir
        .join(pharos_store_schema::paths::REPLICA_DB)
        .try_exists()?
        && !data_dir
            .join(pharos_replica::NODE_AUTHORITY_DB)
            .try_exists()?
    {
        return Ok(());
    }
    let store = AuthorityStore::open_existing(data_dir).map_err(storage)?;
    let pending = store.pairing_publications(true).map_err(storage)?;
    if !pending.is_empty() && matches!(store, AuthorityStore::Node(_)) {
        return Err(invalid(
            "pending node publication requires explicit recovery with writer fencing",
        ));
    }
    if pending.len() > 1 {
        return Err(invalid(
            "multiple pending issuer publications require explicit recovery",
        ));
    }
    for record in pending {
        let plan: PublicationPlan = serde_json::from_str(&record.plan_json)?;
        let identity: MeshNodeIdentity = serde_json::from_str(&plan.identity)?;
        if record.issuer_device_id != identity.device_id {
            return Err(invalid("pending publication belongs to another issuer"));
        }
        publish(
            data_dir,
            &store,
            &record.invitation_sha256,
            &plan,
            &mut |_| {},
        )?;
    }
    Ok(())
}

fn publish(
    data_dir: &Path,
    store: &AuthorityStore,
    digest: &[u8; 32],
    plan: &PublicationPlan,
    checkpoint: &mut dyn FnMut(&str),
) -> Result<(), MeshError> {
    let identity: MeshNodeIdentity = serde_json::from_str(&plan.identity)?;
    let signing = crate::load_signing_key(data_dir)?;
    let current_identity = crate::pairing_join::snapshot(data_dir, "node-identity.json")?;
    let current_peers = crate::pairing_join::snapshot(data_dir, "peers.json")?;
    if plan.version != 1
        || current_identity.as_deref() != Some(&plan.identity)
        || base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().as_bytes())
            != identity.signing_public_key_b64
        || crate::pairing_join::local_endpoint(data_dir)? != plan.local_endpoint_id
        || identity.trust_group_id != plan.acceptance.trust_group_id
        || identity.membership_epoch != plan.acceptance.membership_epoch
        || !(current_peers == plan.previous_peers || current_peers.as_deref() == Some(&plan.peers))
    {
        return Err(invalid(
            "pending pairing publication identity/configuration changed; explicit recovery required",
        ));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&plan.acceptance.invitation_digest_b64)
        .map_err(|_| invalid("pending publication digest"))?;
    if decoded.as_slice() != digest {
        return Err(invalid("pending publication digest mismatch"));
    }
    let key: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(&plan.acceptance.accepter_signing_public_key_b64)
        .map_err(|_| invalid("pending publication peer key"))?
        .try_into()
        .map_err(|_| invalid("pending publication peer key length"))?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(&plan.acceptance.signature_b64)
        .map_err(|_| invalid("pending publication signature"))?;
    ed25519_dalek::VerifyingKey::from_bytes(&key)
        .map_err(|_| invalid("pending publication peer key"))?
        .verify_strict(
            &crate::pairing::unsigned_acceptance_bytes(&plan.acceptance)?,
            &ed25519_dalek::Signature::from_slice(&signature)
                .map_err(|_| invalid("pending publication signature"))?,
        )
        .map_err(|_| invalid("pending publication signature mismatch"))?;
    let receipt = store
        .pairing_receipt_for_invitation(&identity.device_id, digest)
        .map_err(storage)?
        .ok_or_else(|| invalid("pending publication receipt missing"))?;
    if receipt.acceptance_sha256
        != <[u8; 32]>::from(Sha256::digest(serde_json::to_vec(&plan.acceptance)?))
        || receipt.peer_device_id != plan.acceptance.accepter_device_id
        || receipt.peer_endpoint_id != plan.acceptance.accepter_endpoint_id
    {
        return Err(invalid("pending publication receipt mismatch"));
    }
    let group = store
        .get_trust_group(&identity.trust_group_id)
        .map_err(storage)?
        .ok_or_else(|| invalid("pending publication trust group missing"))?;
    if group.membership_epoch
        != i64::try_from(identity.membership_epoch)
            .map_err(|_| invalid("membership epoch range"))?
    {
        return Err(invalid("pending publication epoch changed"));
    }
    let devices = store.list_device_identities().map_err(storage)?;
    for (id, key, roles) in [
        (
            &identity.device_id,
            &identity.signing_public_key_b64,
            &identity.roles,
        ),
        (
            &plan.acceptance.accepter_device_id,
            &plan.acceptance.accepter_signing_public_key_b64,
            &plan.acceptance.accepter_roles,
        ),
    ] {
        let pinned = devices
            .iter()
            .find(|d| &d.device_id == id && &d.public_key_pem == key)
            .ok_or_else(|| invalid("pending publication pinned key changed"))?;
        let meta: serde_json::Value = serde_json::from_str(&pinned.meta_json)?;
        if meta.get("roles") != Some(&serde_json::to_value(roles)?) {
            return Err(invalid("pending publication roles changed"));
        }
    }
    let peers: Vec<MeshPeerRecord> = serde_json::from_str(&plan.peers)?;
    let peer = peers
        .iter()
        .find(|p| p.device_id == plan.acceptance.accepter_device_id)
        .ok_or_else(|| invalid("pending publication peer missing"))?;
    if peer.endpoint_id != plan.acceptance.accepter_endpoint_id
        || peer.roles != plan.acceptance.accepter_roles
    {
        return Err(invalid(
            "pending publication peer differs from signed acceptance",
        ));
    }
    for peer in peers {
        crate::validate_peer_record(&peer)?;
    }
    if current_peers.as_deref() != Some(&plan.peers) {
        crate::pairing_join::replace_snapshot(data_dir, "peers.json", &plan.peers)?;
    }
    checkpoint("peers");
    store
        .complete_pairing_publication(&identity.device_id, digest)
        .map_err(storage)?;
    checkpoint("complete");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_replica::ReplicaStore;
    fn fixture(root: &Path) -> (std::path::PathBuf, TrustInvitation, TrustAcceptance) {
        let issuer = root.join("issuer");
        let (identity, signing) = crate::init_node(&issuer, "Issuer").unwrap();
        let secret = pharos_iroh::SecretKey::generate();
        crate::write_new_identity_file(&issuer.join("iroh-secret.key"), &secret.to_bytes())
            .unwrap();
        let invitation = crate::issue_invitation(
            &signing,
            crate::IssueInvitationArgs {
                trust_group_id: &identity.trust_group_id,
                membership_epoch: identity.membership_epoch,
                inviter_device_id: &identity.device_id,
                inviter_endpoint_id: &secret.public().to_string(),
                inviter_address_ticket: "",
                inviter_roles: identity.roles.clone(),
                requested_roles: vec!["host".into(), "replica".into()],
                lifetime_ms: 600_000,
            },
        )
        .unwrap();
        let accepter = root.join("acceptor");
        crate::init_node(&accepter, "Acceptor").unwrap();
        crate::write_new_identity_file(
            &accepter.join("iroh-secret.key"),
            &pharos_iroh::SecretKey::generate().to_bytes(),
        )
        .unwrap();
        let acceptance = crate::join_invitation(&accepter, &invitation, vec!["host".into()])
            .unwrap()
            .acceptance;
        (issuer, invitation, acceptance)
    }
    fn digest(invitation: &TrustInvitation) -> [u8; 32] {
        Sha256::digest(serde_json::to_vec(invitation).unwrap()).into()
    }
    fn prepare_only(path: &Path, invitation: &TrustInvitation, acceptance: &TrustAcceptance) {
        let result = std::panic::catch_unwind(|| {
            publish_with_checkpoint(path, invitation, acceptance, &mut |stage| {
                if stage == "prepared" {
                    panic!("owned crash checkpoint");
                }
            })
        });
        assert!(result.is_err());
    }
    #[test]
    fn publishes_same_signed_peer_preserves_identity_and_replay_never_restores_revocation() {
        let root = tempfile::tempdir().unwrap();
        let (issuer, invitation, acceptance) = fixture(root.path());
        let before = ["node-identity.json", "signing.key", "iroh-secret.key"]
            .map(|name| std::fs::read(issuer.join(name)).unwrap());
        let receipt = publish_acceptance(&issuer, &invitation, &acceptance).unwrap();
        assert!(!receipt.replayed);
        let peers = crate::load_peers(&issuer).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].device_id, acceptance.accepter_device_id);
        assert_eq!(peers[0].endpoint_id, acceptance.accepter_endpoint_id);
        assert_eq!(peers[0].roles, acceptance.accepter_roles);
        assert_eq!(
            before,
            ["node-identity.json", "signing.key", "iroh-secret.key"]
                .map(|name| std::fs::read(issuer.join(name)).unwrap())
        );
        let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
        assert!(store.pairing_publications(true).unwrap().is_empty());
        assert!(store.pairing_publications(false).unwrap()[0].complete);
        let plan = &store.pairing_publications(false).unwrap()[0].plan_json;
        assert!(!plan.contains(&invitation.nonce_b64));
        let mut peer = store
            .list_device_identities()
            .unwrap()
            .into_iter()
            .find(|d| d.device_id == acceptance.accepter_device_id)
            .unwrap();
        peer.meta_json = "{\"roles\":[]}".into();
        store
            .pin_device_identity(&peer.device_id, &peer.public_key_pem, &peer.meta_json)
            .unwrap();
        std::fs::write(issuer.join("peers.json"), "[]").unwrap();
        let replay = publish_acceptance(&issuer, &invitation, &acceptance).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.recorded_at_ms, receipt.recorded_at_ms);
        assert!(crate::load_peers(&issuer).unwrap().is_empty());
        assert_eq!(
            store
                .list_device_identities()
                .unwrap()
                .into_iter()
                .find(|d| d.device_id == peer.device_id)
                .unwrap()
                .meta_json,
            peer.meta_json
        );
    }
    #[test]
    fn invalid_local_signing_key_or_self_endpoint_never_records_admission() {
        for conflict in ["signing", "endpoint"] {
            let root = tempfile::tempdir().unwrap();
            let (issuer, invitation, mut acceptance) = fixture(root.path());
            if conflict == "signing" {
                let key = ed25519_dalek::SigningKey::generate(&mut rand::rngs::OsRng);
                std::fs::write(issuer.join("signing.key"), key.to_bytes()).unwrap();
            } else {
                let key = crate::load_signing_key(&root.path().join("acceptor")).unwrap();
                // Sign the adversarial claim directly: the creation helper
                // correctly refuses a peer claiming the issuer endpoint.
                acceptance.accepter_endpoint_id = invitation.inviter_endpoint_id.clone();
                acceptance.signature_b64 = base64::engine::general_purpose::STANDARD.encode(
                    ed25519_dalek::Signer::sign(
                        &key,
                        &crate::pairing::unsigned_acceptance_bytes(&acceptance).unwrap(),
                    )
                    .to_bytes(),
                );
            }
            assert!(publish_acceptance(&issuer, &invitation, &acceptance).is_err());
            let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
            assert!(
                store
                    .pairing_receipt_for_invitation(
                        &invitation.inviter_device_id,
                        &digest(&invitation)
                    )
                    .unwrap()
                    .is_none()
            );
            assert!(store.pairing_publications(false).unwrap().is_empty());
            assert!(
                !store
                    .list_device_identities()
                    .unwrap()
                    .iter()
                    .any(|d| d.device_id == acceptance.accepter_device_id)
            );
        }
    }

    #[test]
    fn bad_signature_and_directory_conflict_do_not_redeem_or_pin() {
        let root = tempfile::tempdir().unwrap();
        let (issuer, invitation, acceptance) = fixture(root.path());
        let mut bad = acceptance.clone();
        bad.signature_b64 = base64::engine::general_purpose::STANDARD.encode([0u8; 64]);
        assert!(publish_acceptance(&issuer, &invitation, &bad).is_err());
        let peer = MeshPeerRecord {
            device_id: "different-owner".into(),
            endpoint_id: acceptance.accepter_endpoint_id.clone(),
            display_name: "Existing".into(),
            roles: vec!["host".into()],
            endpoint_addr_json: None,
            tcp_address: None,
        };
        crate::save_peer(&issuer, &peer).unwrap();
        let before = std::fs::read(issuer.join("peers.json")).unwrap();
        assert!(publish_acceptance(&issuer, &invitation, &acceptance).is_err());
        let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
        assert!(
            store
                .pairing_receipt_for_invitation(&invitation.inviter_device_id, &digest(&invitation))
                .unwrap()
                .is_none()
        );
        assert!(store.pairing_publications(false).unwrap().is_empty());
        assert!(
            !store
                .list_device_identities()
                .unwrap()
                .iter()
                .any(|p| p.device_id == acceptance.accepter_device_id)
        );
        assert_eq!(std::fs::read(issuer.join("peers.json")).unwrap(), before);
    }
    #[test]
    fn pending_publication_refuses_configuration_epoch_and_role_changes() {
        for conflict in ["file", "epoch", "roles"] {
            let root = tempfile::tempdir().unwrap();
            let (issuer, invitation, acceptance) = fixture(root.path());
            prepare_only(&issuer, &invitation, &acceptance);
            let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
            match conflict {
                "file" => std::fs::write(issuer.join("peers.json"), "[]").unwrap(),
                "epoch" => store
                    .upsert_trust_group(
                        &invitation.trust_group_id,
                        invitation.membership_epoch as i64 + 1,
                        "{}",
                    )
                    .unwrap(),
                _ => {
                    let mut peer = store
                        .list_device_identities()
                        .unwrap()
                        .into_iter()
                        .find(|d| d.device_id == acceptance.accepter_device_id)
                        .unwrap();
                    peer.meta_json = "{\"roles\":[]}".into();
                    store
                        .pin_device_identity(&peer.device_id, &peer.public_key_pem, &peer.meta_json)
                        .unwrap();
                }
            }
            let before = crate::pairing_join::snapshot(&issuer, "peers.json").unwrap();
            assert!(
                crate::load_or_init_node(&issuer, "Do not replace").is_err(),
                "{conflict}"
            );
            assert_eq!(
                crate::pairing_join::snapshot(&issuer, "peers.json").unwrap(),
                before
            );
            assert_eq!(store.pairing_publications(true).unwrap().len(), 1);
        }
    }
    #[test]
    fn concurrent_exact_publications_have_one_original_receipt() {
        let root = tempfile::tempdir().unwrap();
        let (issuer, invitation, acceptance) = fixture(root.path());
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let p = issuer.clone();
                let i = invitation.clone();
                let a = acceptance.clone();
                std::thread::spawn(move || publish_acceptance(&p, &i, &a).unwrap())
            })
            .collect();
        let receipts: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(receipts.iter().filter(|r| !r.replayed).count(), 1);
        assert!(
            receipts
                .iter()
                .all(|r| r.recorded_at_ms == receipts[0].recorded_at_ms)
        );
        assert_eq!(crate::load_peers(&issuer).unwrap().len(), 1);
    }
    #[test]
    fn primitive_only_receipt_is_not_silently_promoted_to_published_authority() {
        let root = tempfile::tempdir().unwrap();
        let (issuer, invitation, acceptance) = fixture(root.path());
        let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
        crate::redeem_acceptance(
            &store,
            &crate::load_identity(&issuer).unwrap(),
            &invitation.inviter_endpoint_id,
            &invitation,
            &acceptance,
        )
        .unwrap();
        assert!(publish_acceptance(&issuer, &invitation, &acceptance).is_err());
        assert!(store.pairing_publications(false).unwrap().is_empty());
        assert!(crate::load_peers(&issuer).unwrap().is_empty());
    }
    #[test]
    fn ordinary_restart_recovers_each_issuer_publication_process_exit() {
        for stage in ["prepared", "peers", "complete"] {
            let root = tempfile::tempdir().unwrap();
            let (issuer, invitation, acceptance) = fixture(root.path());
            std::fs::write(
                root.path().join("invitation.json"),
                serde_json::to_vec(&invitation).unwrap(),
            )
            .unwrap();
            std::fs::write(
                root.path().join("acceptance.json"),
                serde_json::to_vec(&acceptance).unwrap(),
            )
            .unwrap();
            let identity = std::fs::read(issuer.join("node-identity.json")).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pairing_publish::tests::issuer_publication_crash_child",
                    "--ignored",
                ])
                .env("PHAROS_PUBLICATION_CRASH_ROOT", root.path())
                .env("PHAROS_PUBLICATION_CRASH_STAGE", stage)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(79));
            crate::load_or_init_node(&issuer, "Never rename").unwrap();
            assert_eq!(
                std::fs::read(issuer.join("node-identity.json")).unwrap(),
                identity
            );
            let recovered_peers = crate::load_peers(&issuer).unwrap();
            assert_eq!(recovered_peers.len(), 1);
            assert_eq!(recovered_peers[0].device_id, acceptance.accepter_device_id);
            assert!(
                ReplicaStore::open_mesh_dir(&issuer)
                    .unwrap()
                    .pairing_publications(true)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                publish_acceptance(&issuer, &invitation, &acceptance)
                    .unwrap()
                    .replayed
            );
        }
    }
    #[test]
    #[ignore = "real abrupt process helper invoked by parent"]
    fn issuer_publication_crash_child() {
        let root =
            std::path::PathBuf::from(std::env::var("PHAROS_PUBLICATION_CRASH_ROOT").unwrap());
        let stage = std::env::var("PHAROS_PUBLICATION_CRASH_STAGE").unwrap();
        let invitation: TrustInvitation =
            serde_json::from_slice(&std::fs::read(root.join("invitation.json")).unwrap()).unwrap();
        let acceptance: TrustAcceptance =
            serde_json::from_slice(&std::fs::read(root.join("acceptance.json")).unwrap()).unwrap();
        publish_with_checkpoint(
            &root.join("issuer"),
            &invitation,
            &acceptance,
            &mut |point| {
                if point == stage {
                    unsafe { libc::_exit(79) }
                }
            },
        )
        .unwrap();
        panic!("checkpoint not reached");
    }
}
