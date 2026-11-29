//! Join admission and restart-safe publication into the existing node files.
use std::path::Path;

use base64::Engine;
use pharos_replica::{AuthorityStore, DeviceIdentityRow, PairingJoinRegistration};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{MeshError, MeshNodeIdentity, MeshPeerRecord, TrustAcceptance, TrustInvitation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingJoinOutcome {
    pub acceptance: TrustAcceptance,
    /// Configuration is durable; this does not promise live route activation.
    pub replayed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinPlan {
    version: u32,
    previous_identity: String,
    identity: String,
    previous_peers: Option<String>,
    peers: String,
    local_endpoint_id: String,
    inviter_public_key: String,
    inviter_device_id: String,
    acceptance: TrustAcceptance,
}

fn invalid(reason: &str) -> MeshError {
    MeshError::Replica(reason.into())
}
fn storage(error: pharos_replica::ReplicaStoreError) -> MeshError {
    MeshError::Replica(error.to_string())
}
pub(super) fn snapshot(data_dir: &Path, name: &str) -> Result<Option<String>, MeshError> {
    // A dangling link is lost material, never an absent configuration.
    match std::fs::symlink_metadata(data_dir.join(name)) {
        Ok(_) => Ok(Some(std::fs::read_to_string(data_dir.join(name))?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub(super) fn local_endpoint(data_dir: &Path) -> Result<String, MeshError> {
    let key: [u8; 32] = std::fs::read(data_dir.join("iroh-secret.key"))?
        .try_into()
        .map_err(|_| invalid("invalid persisted transport identity"))?;
    Ok(pharos_iroh::SecretKey::from_bytes(&key)
        .public()
        .to_string())
}

/// Accept on an already initialized node. Preserve its device/signing/transport
/// identity. The caller must own the daemon topology before exposing routes;
/// this synchronous Core operation does not advertise online activation.
pub fn join_invitation(
    data_dir: &Path,
    invitation: &TrustInvitation,
    roles: Vec<String>,
) -> Result<PairingJoinOutcome, MeshError> {
    join_with_checkpoint(data_dir, invitation, roles, &mut |_| {})
}

fn join_with_checkpoint(
    data_dir: &Path,
    invitation: &TrustInvitation,
    roles: Vec<String>,
    checkpoint: &mut dyn FnMut(&str),
) -> Result<PairingJoinOutcome, MeshError> {
    let _lock = crate::lock_identity(data_dir)?;
    recover_locked(data_dir)?;
    crate::pairing_publish::recover_locked(data_dir)?;
    let previous_identity = snapshot(data_dir, "node-identity.json")?
        .ok_or_else(|| invalid("pairing requires an existing registered node"))?;
    let mut identity: MeshNodeIdentity = serde_json::from_str(&previous_identity)?;
    let signing = crate::load_signing_key(data_dir)?;
    if base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().as_bytes())
        != identity.signing_public_key_b64
    {
        return Err(invalid("pairing local signing identity does not match"));
    }
    let endpoint = local_endpoint(data_dir)?;
    let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(invitation)?).into();
    let store = AuthorityStore::open_existing(data_dir).map_err(storage)?;
    if let Some(record) = store.pairing_join(&digest).map_err(storage)? {
        let plan: JoinPlan = serde_json::from_str(&record.plan_json)?;
        // Read the old result without restoring files/roles or accepting changed
        // local authority. No fresh acceptance timestamp or signature on retry.
        if record.local_device_id != identity.device_id
            || endpoint != plan.local_endpoint_id
            || identity.trust_group_id != plan.acceptance.trust_group_id
            || identity.membership_epoch != plan.acceptance.membership_epoch
            || identity.signing_public_key_b64 != plan.acceptance.accepter_signing_public_key_b64
            || roles != plan.acceptance.accepter_roles
        {
            return Err(invalid(
                "pairing replay does not match current identity or requested roles",
            ));
        }
        verify_pins(&store, &identity, &plan, false)?;
        return Ok(PairingJoinOutcome {
            acceptance: plan.acceptance,
            replayed: true,
        });
    }
    // All signed input, endpoints and existing directory constraints are checked
    // before recording admission or changing any persistent authority.
    let acceptance =
        crate::accept_invitation(invitation, &signing, &identity.device_id, &endpoint, roles)?;
    crate::verify_acceptance(invitation, &acceptance)?;
    i64::try_from(invitation.membership_epoch).map_err(|_| invalid("membership epoch range"))?;
    let peer = MeshPeerRecord {
        device_id: invitation.inviter_device_id.clone(),
        endpoint_id: invitation.inviter_endpoint_id.clone(),
        display_name: invitation.inviter_device_id.clone(),
        roles: invitation.inviter_roles.clone(),
        endpoint_addr_json: if invitation.inviter_address_ticket.is_empty() {
            None
        } else {
            Some(invitation.inviter_address_ticket.clone())
        },
        tcp_address: None,
    };
    if crate::validate_peer_record(&peer)? != peer.endpoint_id {
        return Err(invalid("noncanonical inviter endpoint"));
    }
    let previous_peers = snapshot(data_dir, "peers.json")?;
    let mut peers: Vec<MeshPeerRecord> = previous_peers
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let mut owners = std::collections::BTreeSet::new();
    let mut endpoints = std::collections::BTreeSet::new();
    for known in &peers {
        let canonical = crate::validate_peer_record(known)?;
        if known.device_id == identity.device_id
            || canonical == endpoint
            || !owners.insert(known.device_id.clone())
            || !endpoints.insert(canonical.clone())
            || (known.device_id == peer.device_id && canonical != peer.endpoint_id)
            || (known.device_id != peer.device_id && canonical == peer.endpoint_id)
        {
            return Err(invalid("pairing conflicts with the registered directory"));
        }
    }
    if identity.trust_group_id != invitation.trust_group_id && !peers.is_empty() {
        return Err(invalid("paired node cannot silently change trust groups"));
    }
    let previous_group = identity.trust_group_id.clone();
    let previous_epoch = i64::try_from(identity.membership_epoch)
        .map_err(|_| invalid("local membership epoch range"))?;
    if identity.trust_group_id != invitation.trust_group_id {
        identity.roles = acceptance.accepter_roles.clone();
    }
    identity.trust_group_id = invitation.trust_group_id.clone();
    identity.membership_epoch = invitation.membership_epoch;
    peers.retain(|known| known.device_id != peer.device_id);
    peers.push(peer);
    let plan = JoinPlan {
        version: 1,
        previous_identity,
        identity: serde_json::to_string_pretty(&identity)?,
        previous_peers,
        peers: serde_json::to_string_pretty(&peers)?,
        local_endpoint_id: endpoint,
        inviter_public_key: invitation.inviter_signing_public_key_b64.clone(),
        inviter_device_id: invitation.inviter_device_id.clone(),
        acceptance: acceptance.clone(),
    };
    store.prepare_pairing_join(&PairingJoinRegistration {
        invitation_sha256: digest,
        local: DeviceIdentityRow {device_id: identity.device_id.clone(),
            public_key_pem: identity.signing_public_key_b64.clone(),
            meta_json: serde_json::json!({"displayName":identity.display_name,"roles":identity.roles}).to_string()},
        peer: DeviceIdentityRow {device_id: invitation.inviter_device_id.clone(),
            public_key_pem: invitation.inviter_signing_public_key_b64.clone(),
            meta_json: serde_json::json!({"roles":invitation.inviter_roles,"endpointId":invitation.inviter_endpoint_id}).to_string()},
        previous_group_id: previous_group, previous_epoch,
        group_id: identity.trust_group_id, epoch: identity.membership_epoch as i64,
        plan_json: serde_json::to_string(&plan)?,
    }).map_err(storage)?;
    checkpoint("prepared");
    publish(data_dir, &store, &digest, &plan, checkpoint)?;
    Ok(PairingJoinOutcome {
        acceptance,
        replayed: false,
    })
}

/// Called under identity.lock before ordinary startup or peer edits.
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
    if let Some(record) = store.pending_pairing_join().map_err(storage)? {
        if matches!(store, AuthorityStore::Node(_)) {
            return Err(invalid(
                "pending node join requires explicit recovery with writer fencing",
            ));
        }
        let plan: JoinPlan = serde_json::from_str(&record.plan_json)?;
        if record.local_device_id != plan.acceptance.accepter_device_id {
            return Err(invalid("pending pairing belongs to another local device"));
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
    plan: &JoinPlan,
    checkpoint: &mut dyn FnMut(&str),
) -> Result<(), MeshError> {
    let before: MeshNodeIdentity = serde_json::from_str(&plan.previous_identity)?;
    let after: MeshNodeIdentity = serde_json::from_str(&plan.identity)?;
    let key = crate::load_signing_key(data_dir)?;
    if plan.version != 1
        || before.device_id != after.device_id
        || before.signing_public_key_b64 != after.signing_public_key_b64
        || after.device_id != plan.acceptance.accepter_device_id
        || after.signing_public_key_b64 != plan.acceptance.accepter_signing_public_key_b64
        || after.signing_public_key_b64
            != base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes())
        || after.trust_group_id != plan.acceptance.trust_group_id
        || after.membership_epoch != plan.acceptance.membership_epoch
        || local_endpoint(data_dir)? != plan.local_endpoint_id
        || plan.local_endpoint_id != plan.acceptance.accepter_endpoint_id
    {
        return Err(invalid(
            "pending pairing join identity changed; explicit recovery required",
        ));
    }
    let accepted_digest = base64::engine::general_purpose::STANDARD
        .decode(&plan.acceptance.invitation_digest_b64)
        .map_err(|_| invalid("invalid pending invitation digest"))?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(&plan.acceptance.signature_b64)
        .map_err(|_| invalid("invalid pending acceptance signature"))?;
    if accepted_digest.as_slice() != digest {
        return Err(invalid("pending invitation digest mismatch"));
    }
    key.verifying_key()
        .verify_strict(
            &crate::pairing::unsigned_acceptance_bytes(&plan.acceptance)?,
            &ed25519_dalek::Signature::from_slice(&signature)
                .map_err(|_| invalid("invalid pending acceptance signature"))?,
        )
        .map_err(|_| invalid("pending acceptance signature mismatch"))?;
    verify_pins(store, &after, plan, true)?;
    let peers: Vec<MeshPeerRecord> = serde_json::from_str(&plan.peers)?;
    for peer in peers {
        crate::validate_peer_record(&peer)?;
    }
    let current_identity = snapshot(data_dir, "node-identity.json")?;
    let current_peers = snapshot(data_dir, "peers.json")?;
    // Check BOTH snapshots before writing either; a conflicting edit must not
    // partially restore a previously removed peer or stale trust identity.
    if !(current_identity.as_deref() == Some(&plan.previous_identity)
        || current_identity.as_deref() == Some(&plan.identity))
        || !(current_peers == plan.previous_peers || current_peers.as_deref() == Some(&plan.peers))
    {
        return Err(invalid(
            "pending pairing configuration changed; explicit recovery required",
        ));
    }
    if current_peers.as_deref() != Some(&plan.peers) {
        replace_snapshot(data_dir, "peers.json", &plan.peers)?;
    }
    checkpoint("peers");
    if current_identity.as_deref() != Some(&plan.identity) {
        replace_snapshot(data_dir, "node-identity.json", &plan.identity)?;
    }
    checkpoint("identity");
    store.complete_pairing_join(digest).map_err(storage)?;
    checkpoint("complete");
    Ok(())
}

fn verify_pins(
    store: &AuthorityStore,
    identity: &MeshNodeIdentity,
    plan: &JoinPlan,
    check_roles: bool,
) -> Result<(), MeshError> {
    let group = store
        .get_trust_group(&identity.trust_group_id)
        .map_err(storage)?
        .ok_or_else(|| invalid("pending pairing trust group missing"))?;
    let devices = store.list_device_identities().map_err(storage)?;
    if group.membership_epoch
        != i64::try_from(identity.membership_epoch)
            .map_err(|_| invalid("membership epoch range"))?
        || !devices.iter().any(|d| {
            d.device_id == identity.device_id && d.public_key_pem == identity.signing_public_key_b64
        })
        || !devices.iter().any(|d| {
            d.device_id == plan.inviter_device_id && d.public_key_pem == plan.inviter_public_key
        })
    {
        return Err(invalid(
            "pending pairing trust authority changed; explicit recovery required",
        ));
    }
    if check_roles {
        let peers: Vec<MeshPeerRecord> = serde_json::from_str(&plan.peers)?;
        let peer = peers
            .iter()
            .find(|p| p.device_id == plan.inviter_device_id)
            .ok_or_else(|| invalid("pending pairing inviter missing from configuration"))?;
        for (device, roles) in [
            (&identity.device_id, &identity.roles),
            (&peer.device_id, &peer.roles),
        ] {
            let pinned = devices
                .iter()
                .find(|d| &d.device_id == device)
                .ok_or_else(|| invalid("pending pairing device missing"))?;
            let metadata: serde_json::Value = serde_json::from_str(&pinned.meta_json)?;
            if metadata.get("roles") != Some(&serde_json::to_value(roles)?) {
                return Err(invalid(
                    "pending pairing roles changed; explicit recovery required",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn replace_snapshot(
    data_dir: &Path,
    name: &str,
    contents: &str,
) -> Result<(), MeshError> {
    let temporary = data_dir.join(format!("{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    crate::write_new_identity_file(&temporary, contents.as_bytes())?;
    if let Err(error) = std::fs::rename(&temporary, data_dir.join(name)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }
    std::fs::File::open(data_dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        IssueInvitationArgs, init_node, issue_invitation, load_identity, load_or_init_node,
    };
    use pharos_replica::ReplicaStore;

    fn fixture(root: &Path) -> (std::path::PathBuf, TrustInvitation) {
        let issuer = root.join("issuer");
        let (identity, signing) = init_node(&issuer, "Issuer").unwrap();
        let endpoint = pharos_iroh::SecretKey::generate();
        crate::write_new_identity_file(&issuer.join("iroh-secret.key"), &endpoint.to_bytes())
            .unwrap();
        let invitation = issue_invitation(
            &signing,
            IssueInvitationArgs {
                trust_group_id: &identity.trust_group_id,
                membership_epoch: identity.membership_epoch,
                inviter_device_id: &identity.device_id,
                inviter_endpoint_id: &endpoint.public().to_string(),
                inviter_address_ticket: "",
                inviter_roles: identity.roles,
                requested_roles: vec!["host".into(), "replica".into()],
                lifetime_ms: 60_000,
            },
        )
        .unwrap();
        let local = root.join("acceptor");
        init_node(&local, "Permanent registered device").unwrap();
        crate::write_new_identity_file(
            &local.join("iroh-secret.key"),
            &pharos_iroh::SecretKey::generate().to_bytes(),
        )
        .unwrap();
        (local, invitation)
    }
    fn roles() -> Vec<String> {
        vec!["host".into(), "replica".into()]
    }
    fn digest(invitation: &TrustInvitation) -> [u8; 32] {
        Sha256::digest(serde_json::to_vec(invitation).unwrap()).into()
    }
    fn files(local: &Path) -> (Option<String>, Option<String>, Vec<u8>, Vec<u8>) {
        (
            snapshot(local, "node-identity.json").unwrap(),
            snapshot(local, "peers.json").unwrap(),
            std::fs::read(local.join("signing.key")).unwrap(),
            std::fs::read(local.join("iroh-secret.key")).unwrap(),
        )
    }

    #[test]
    fn joins_existing_device_and_issuer_redeems_the_same_signed_acceptance() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let before = load_identity(&local).unwrap();
        let keys = files(&local);
        let outcome = join_invitation(&local, &invitation, roles()).unwrap();
        assert!(!outcome.replayed);
        crate::verify_acceptance(&invitation, &outcome.acceptance).unwrap();
        let after = load_or_init_node(&local, "Do not rename").unwrap();
        assert_eq!(after.device_id, before.device_id);
        assert_eq!(after.display_name, before.display_name);
        assert_eq!(after.trust_group_id, invitation.trust_group_id);
        assert_eq!(after.roles, roles());
        assert_eq!(files(&local).2, keys.2);
        assert_eq!(files(&local).3, keys.3);
        let peers = crate::load_peers(&local).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].device_id, invitation.inviter_device_id);
        let issuer = root.path().join("issuer");
        let store = ReplicaStore::open_mesh_dir(&issuer).unwrap();
        let receipt = crate::redeem_acceptance(
            &store,
            &load_identity(&issuer).unwrap(),
            &invitation.inviter_endpoint_id,
            &invitation,
            &outcome.acceptance,
        )
        .unwrap();
        assert_eq!(receipt.peer_device_id, before.device_id);
        let record = ReplicaStore::open_mesh_dir(&local)
            .unwrap()
            .pairing_join(&digest(&invitation))
            .unwrap()
            .unwrap();
        assert!(record.complete);
        assert!(!record.plan_json.contains(&invitation.nonce_b64));
        use std::os::unix::fs::PermissionsExt;
        for name in ["node-identity.json", "peers.json"] {
            assert_eq!(
                std::fs::metadata(local.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn invalid_signed_input_or_address_does_not_publish_or_pin_authority() {
        for bad_address in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (local, mut invitation) = fixture(root.path());
            if bad_address {
                // A real signature over an unusable address must fail semantic admission.
                let issuer = load_identity(&root.path().join("issuer")).unwrap();
                invitation = issue_invitation(
                    &crate::load_signing_key(&root.path().join("issuer")).unwrap(),
                    IssueInvitationArgs {
                        trust_group_id: &issuer.trust_group_id,
                        membership_epoch: 1,
                        inviter_device_id: &issuer.device_id,
                        inviter_endpoint_id: &invitation.inviter_endpoint_id,
                        inviter_address_ticket: "local",
                        inviter_roles: issuer.roles,
                        requested_roles: roles(),
                        lifetime_ms: 60_000,
                    },
                )
                .unwrap();
            } else {
                invitation.signature_b64 = "invalid-signature".into();
            }
            let before = files(&local);
            assert!(join_invitation(&local, &invitation, roles()).is_err());
            assert_eq!(files(&local), before);
            let store = ReplicaStore::open_mesh_dir(&local).unwrap();
            assert_eq!(store.list_device_identities().unwrap().len(), 1);
            assert!(store.pairing_join(&digest(&invitation)).unwrap().is_none());
            assert!(
                store
                    .get_trust_group(&invitation.trust_group_id)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn completed_replay_returns_original_acceptance_without_restoring_peer_roles() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let first = join_invitation(&local, &invitation, roles()).unwrap();
        let mut peer = crate::load_peers(&local).unwrap().remove(0);
        peer.roles = vec!["replica".into()];
        crate::save_peer(&local, &peer).unwrap();
        let before = files(&local);
        let retry = join_invitation(&local, &invitation, roles()).unwrap();
        assert!(retry.replayed);
        assert_eq!(retry.acceptance, first.acceptance);
        assert_eq!(files(&local), before);
        assert!(join_invitation(&local, &invitation, vec!["controller".into()]).is_err());
        assert_eq!(files(&local), before);
    }

    #[test]
    fn concurrent_exact_joins_create_one_result_without_rotating_identity() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let before = load_identity(&local).unwrap().device_id;
        let results = std::thread::scope(|scope| {
            let tasks: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| join_invitation(&local, &invitation, roles()).unwrap()))
                .collect();
            tasks
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(results.iter().filter(|r| !r.replayed).count(), 1);
        assert!(
            results
                .iter()
                .all(|r| r.acceptance == results[0].acceptance)
        );
        assert_eq!(load_identity(&local).unwrap().device_id, before);
    }

    #[test]
    fn paired_node_cannot_be_silently_moved_into_another_group() {
        let root = tempfile::tempdir().unwrap();
        let (local, first) = fixture(root.path());
        join_invitation(&local, &first, roles()).unwrap();
        let before = files(&local);
        let other = tempfile::tempdir().unwrap();
        let (_, second) = fixture(other.path());
        assert!(join_invitation(&local, &second, roles()).is_err());
        assert_eq!(files(&local), before);
        // Even removing the public peer file must not erase pinned trust history.
        std::fs::remove_file(local.join("peers.json")).unwrap();
        assert!(join_invitation(&local, &second, roles()).is_err());
        assert!(!local.join("peers.json").exists());
        assert_eq!(
            load_identity(&local).unwrap().trust_group_id,
            first.trust_group_id
        );
    }

    #[test]
    fn changed_snapshot_blocks_both_publications_until_explicit_reconciliation() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let before = files(&local);
        let result = join_with_checkpoint(&local, &invitation, roles(), &mut |stage| {
            if stage == "prepared" {
                std::fs::write(local.join("node-identity.json"), "conflicting edit").unwrap();
            }
        });
        assert!(result.is_err());
        assert!(!local.join("peers.json").exists());
        assert!(load_or_init_node(&local, "must not start").is_err());
        assert!(!local.join("peers.json").exists());
        assert_eq!(
            std::fs::read_to_string(local.join("node-identity.json")).unwrap(),
            "conflicting edit"
        );
        std::fs::write(local.join("node-identity.json"), before.0.unwrap()).unwrap();
        assert_eq!(
            load_or_init_node(&local, "recover").unwrap().trust_group_id,
            invitation.trust_group_id
        );
    }

    #[test]
    fn changed_trust_epoch_blocks_recovery_without_restoring_old_authority() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let before = files(&local);
        let result = join_with_checkpoint(&local, &invitation, roles(), &mut |stage| {
            if stage == "prepared" {
                ReplicaStore::open_mesh_dir(&local)
                    .unwrap()
                    .upsert_trust_group(&invitation.trust_group_id, 2, "{}")
                    .unwrap();
            }
        });
        assert!(result.is_err());
        assert_eq!(files(&local), before);
        assert!(load_or_init_node(&local, "recover").is_err());
        assert_eq!(files(&local), before);
    }

    #[test]
    fn changed_pinned_roles_block_pending_publication() {
        let root = tempfile::tempdir().unwrap();
        let (local, invitation) = fixture(root.path());
        let before = files(&local);
        let result = join_with_checkpoint(&local, &invitation, roles(), &mut |stage| {
            if stage == "prepared" {
                ReplicaStore::open_mesh_dir(&local)
                    .unwrap()
                    .pin_device_identity(
                        &invitation.inviter_device_id,
                        &invitation.inviter_signing_public_key_b64,
                        "{\"roles\":[\"replica\"]}",
                    )
                    .unwrap();
            }
        });
        assert!(result.is_err());
        assert_eq!(files(&local), before);
        assert!(load_or_init_node(&local, "recover").is_err());
        assert_eq!(files(&local), before);
    }

    #[test]
    fn ordinary_restart_recovers_every_durable_publication_crash_point() {
        for stage in ["prepared", "peers", "identity", "complete"] {
            let root = tempfile::tempdir().unwrap();
            let (local, invitation) = fixture(root.path());
            let before = files(&local);
            crate::write_new_identity_file(
                &root.path().join("invitation.json"),
                &serde_json::to_vec(&invitation).unwrap(),
            )
            .unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pairing_join::tests::abrupt_join_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("PHAROS_JOIN_TEST_ROOT", root.path())
                .env("PHAROS_JOIN_TEST_STAGE", stage)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(77),
                "{stage}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let recovered = load_or_init_node(&local, "New compute name").unwrap();
            assert_eq!(
                recovered.trust_group_id, invitation.trust_group_id,
                "{stage}"
            );
            assert_eq!(files(&local).2, before.2);
            assert_eq!(files(&local).3, before.3);
            assert_eq!(crate::load_peers(&local).unwrap().len(), 1);
            let retry = join_invitation(&local, &invitation, roles()).unwrap();
            assert!(retry.replayed);
            assert!(
                ReplicaStore::open_mesh_dir(&local)
                    .unwrap()
                    .pending_pairing_join()
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    #[ignore = "abrupt subprocess helper exercised by ordinary_restart_recovers_every_durable_publication_crash_point"]
    fn abrupt_join_child() {
        let root = std::path::PathBuf::from(
            std::env::var_os("PHAROS_JOIN_TEST_ROOT").expect("owned test root"),
        );
        let target = std::env::var("PHAROS_JOIN_TEST_STAGE").unwrap();
        let invitation =
            serde_json::from_slice(&std::fs::read(root.join("invitation.json")).unwrap()).unwrap();
        join_with_checkpoint(&root.join("acceptor"), &invitation, roles(), &mut |stage| {
            if stage == target {
                unsafe { libc::_exit(77) }
            }
        })
        .unwrap();
        panic!("requested crash point was not reached");
    }
}
