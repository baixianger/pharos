//! Signed trust-group invitation and acceptance contracts.
//!
//! This is a Rust-native pairing envelope inspired by Swift
//! `MeshTrustInvitation`, simplified for S3 acceptance. It is not claimed to be
//! bit-compatible with production Swift QR tickets.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
#[derive(Debug, Error)]
pub enum PairingError {
    #[error("invalid invitation: {0}")]
    Invalid(String),
    #[error("expired invitation")]
    Expired,
    #[error("signature verification failed")]
    BadSignature,
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustInvitation {
    pub protocol_version: u32,
    pub trust_group_id: String,
    pub membership_epoch: u64,
    pub inviter_device_id: String,
    pub inviter_endpoint_id: String,
    pub inviter_address_ticket: String,
    pub inviter_signing_public_key_b64: String,
    pub inviter_roles: Vec<String>,
    pub requested_roles: Vec<String>,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub nonce_b64: String,
    pub signature_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustAcceptance {
    pub protocol_version: u32,
    pub trust_group_id: String,
    pub membership_epoch: u64,
    pub accepter_device_id: String,
    pub accepter_endpoint_id: String,
    pub accepter_signing_public_key_b64: String,
    pub accepter_roles: Vec<String>,
    pub invitation_digest_b64: String,
    pub accepted_at_ms: i64,
    pub signature_b64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnsignedInvitation<'a> {
    protocol_version: u32,
    trust_group_id: &'a str,
    membership_epoch: u64,
    inviter_device_id: &'a str,
    inviter_endpoint_id: &'a str,
    inviter_address_ticket: &'a str,
    inviter_signing_public_key_b64: &'a str,
    inviter_roles: &'a [String],
    requested_roles: &'a [String],
    issued_at_ms: i64,
    expires_at_ms: i64,
    nonce_b64: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnsignedAcceptance<'a> {
    protocol_version: u32,
    trust_group_id: &'a str,
    membership_epoch: u64,
    accepter_device_id: &'a str,
    accepter_endpoint_id: &'a str,
    accepter_signing_public_key_b64: &'a str,
    accepter_roles: &'a [String],
    invitation_digest_b64: &'a str,
    accepted_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct IssueInvitationArgs<'a> {
    pub trust_group_id: &'a str,
    pub membership_epoch: u64,
    pub inviter_device_id: &'a str,
    pub inviter_endpoint_id: &'a str,
    pub inviter_address_ticket: &'a str,
    pub inviter_roles: Vec<String>,
    pub requested_roles: Vec<String>,
    pub lifetime_ms: i64,
}

pub fn issue_invitation(
    signing: &SigningKey,
    args: IssueInvitationArgs<'_>,
) -> Result<TrustInvitation, PairingError> {
    if args.membership_epoch == 0 {
        return Err(PairingError::Invalid("membership epoch".into()));
    }
    if !args.inviter_roles.iter().any(|r| r == "controller") {
        return Err(PairingError::Invalid(
            "inviter must include controller role".into(),
        ));
    }
    for value in [
        args.trust_group_id,
        args.inviter_device_id,
        args.inviter_endpoint_id,
    ] {
        validate_identity(value)?;
    }
    validate_roles(&args.inviter_roles)?;
    validate_roles(&args.requested_roles)?;
    let now = now_ms();
    let expires = now
        .checked_add(args.lifetime_ms)
        .filter(|expires| *expires > now)
        .ok_or_else(|| PairingError::Invalid("invitation lifetime".into()))?;
    let mut nonce = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce);
    let mut invitation = TrustInvitation {
        protocol_version: 1,
        trust_group_id: args.trust_group_id.to_string(),
        membership_epoch: args.membership_epoch,
        inviter_device_id: args.inviter_device_id.to_string(),
        inviter_endpoint_id: args.inviter_endpoint_id.to_string(),
        inviter_address_ticket: args.inviter_address_ticket.to_string(),
        inviter_signing_public_key_b64: b64(signing.verifying_key().as_bytes()),
        inviter_roles: args.inviter_roles,
        requested_roles: args.requested_roles,
        issued_at_ms: now,
        expires_at_ms: expires,
        nonce_b64: b64(&nonce),
        signature_b64: String::new(),
    };
    let bytes = unsigned_invitation_bytes(&invitation)?;
    let sig = signing.sign(&bytes);
    invitation.signature_b64 = b64(&sig.to_bytes());
    Ok(invitation)
}

pub fn accept_invitation(
    invitation: &TrustInvitation,
    accepter_signing: &SigningKey,
    accepter_device_id: &str,
    accepter_endpoint_id: &str,
    accepter_roles: Vec<String>,
) -> Result<TrustAcceptance, PairingError> {
    let now = now_ms();
    verify_invitation_at(invitation, now)?;
    validate_acceptance_claims(
        invitation,
        accepter_device_id,
        accepter_endpoint_id,
        &accepter_roles,
    )?;
    let digest = invitation_digest(invitation)?;
    let mut acceptance = TrustAcceptance {
        protocol_version: 1,
        trust_group_id: invitation.trust_group_id.clone(),
        membership_epoch: invitation.membership_epoch,
        accepter_device_id: accepter_device_id.to_string(),
        accepter_endpoint_id: accepter_endpoint_id.to_string(),
        accepter_signing_public_key_b64: b64(accepter_signing.verifying_key().as_bytes()),
        accepter_roles,
        invitation_digest_b64: b64(&digest),
        accepted_at_ms: now,
        signature_b64: String::new(),
    };
    let bytes = unsigned_acceptance_bytes(&acceptance)?;
    let sig = accepter_signing.sign(&bytes);
    acceptance.signature_b64 = b64(&sig.to_bytes());
    Ok(acceptance)
}

pub fn verify_acceptance(
    invitation: &TrustInvitation,
    acceptance: &TrustAcceptance,
) -> Result<(), PairingError> {
    verify_acceptance_at(invitation, acceptance, now_ms())
}

fn verify_acceptance_at(
    invitation: &TrustInvitation,
    acceptance: &TrustAcceptance,
    observed_at_ms: i64,
) -> Result<(), PairingError> {
    verify_invitation_at(invitation, observed_at_ms)?;
    if acceptance.accepted_at_ms < invitation.issued_at_ms
        || acceptance.accepted_at_ms >= invitation.expires_at_ms
        || acceptance.accepted_at_ms > observed_at_ms
    {
        return Err(PairingError::Invalid("acceptance time".into()));
    }
    if acceptance.protocol_version != invitation.protocol_version {
        return Err(PairingError::Invalid("acceptance protocol version".into()));
    }
    validate_acceptance_claims(
        invitation,
        &acceptance.accepter_device_id,
        &acceptance.accepter_endpoint_id,
        &acceptance.accepter_roles,
    )?;
    if acceptance.trust_group_id != invitation.trust_group_id
        || acceptance.membership_epoch != invitation.membership_epoch
    {
        return Err(PairingError::Invalid("acceptance group mismatch".into()));
    }
    let expected = invitation_digest(invitation)?;
    let got = decode_b64(&acceptance.invitation_digest_b64)?;
    if got != expected {
        return Err(PairingError::Invalid("invitation digest mismatch".into()));
    }
    let key_bytes = decode_b64(&acceptance.accepter_signing_public_key_b64)?;
    if key_bytes.len() != 32 {
        return Err(PairingError::Invalid("accepter public key".into()));
    }
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&key_bytes);
    let verifying = VerifyingKey::from_bytes(&pk)
        .map_err(|e| PairingError::Invalid(format!("accepter key: {e}")))?;
    let msg = unsigned_acceptance_bytes(acceptance)?;
    let sig_bytes = decode_b64(&acceptance.signature_b64)?;
    let sig = Signature::from_slice(&sig_bytes)
        .map_err(|e| PairingError::Invalid(format!("acceptance sig: {e}")))?;
    verifying
        .verify(&msg, &sig)
        .map_err(|_| PairingError::BadSignature)?;
    Ok(())
}

fn verify_invitation_at(
    invitation: &TrustInvitation,
    observed_at_ms: i64,
) -> Result<(), PairingError> {
    if invitation.protocol_version != 1 {
        return Err(PairingError::Invalid("protocol version".into()));
    }
    if invitation.membership_epoch == 0 {
        return Err(PairingError::Invalid("membership epoch".into()));
    }
    for value in [
        &invitation.trust_group_id,
        &invitation.inviter_device_id,
        &invitation.inviter_endpoint_id,
    ] {
        validate_identity(value)?;
    }
    validate_roles(&invitation.inviter_roles)?;
    validate_roles(&invitation.requested_roles)?;
    if !invitation.inviter_roles.iter().any(|r| r == "controller") {
        return Err(PairingError::Invalid("inviter must be a controller".into()));
    }
    if invitation.issued_at_ms < 0 || invitation.expires_at_ms <= invitation.issued_at_ms {
        return Err(PairingError::Invalid("invitation lifetime".into()));
    }
    if decode_b64(&invitation.nonce_b64)?.len() != 32 {
        return Err(PairingError::Invalid("invitation nonce".into()));
    }
    if observed_at_ms < invitation.issued_at_ms {
        return Err(PairingError::Invalid("invitation is not yet valid".into()));
    }
    if observed_at_ms >= invitation.expires_at_ms {
        return Err(PairingError::Expired);
    }
    let key_bytes = decode_b64(&invitation.inviter_signing_public_key_b64)?;
    if key_bytes.len() != 32 {
        return Err(PairingError::Invalid("inviter public key".into()));
    }
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&key_bytes);
    let verifying = VerifyingKey::from_bytes(&pk)
        .map_err(|e| PairingError::Invalid(format!("inviter key: {e}")))?;
    let msg = unsigned_invitation_bytes(invitation)?;
    let sig_bytes = decode_b64(&invitation.signature_b64)?;
    let sig = Signature::from_slice(&sig_bytes)
        .map_err(|e| PairingError::Invalid(format!("invitation sig: {e}")))?;
    verifying
        .verify(&msg, &sig)
        .map_err(|_| PairingError::BadSignature)?;
    Ok(())
}

fn validate_identity(value: &str) -> Result<(), PairingError> {
    if value.is_empty()
        || value.trim() != value
        || value.len() > 512
        || value.chars().any(char::is_control)
    {
        return Err(PairingError::Invalid("invalid pairing identity".into()));
    }
    Ok(())
}

fn validate_roles(roles: &[String]) -> Result<(), PairingError> {
    let mut seen = std::collections::BTreeSet::new();
    if roles.is_empty()
        || roles.len() > 16
        || roles.iter().any(|role| {
            role.is_empty()
                || role.len() > 64
                || role.trim() != role
                || role.chars().any(char::is_control)
                || !seen.insert(role)
        })
    {
        return Err(PairingError::Invalid("invalid pairing roles".into()));
    }
    Ok(())
}

fn validate_acceptance_claims(
    invitation: &TrustInvitation,
    device: &str,
    endpoint: &str,
    roles: &[String],
) -> Result<(), PairingError> {
    validate_identity(device)?;
    validate_identity(endpoint)?;
    validate_roles(roles)?;
    if device == invitation.inviter_device_id || endpoint == invitation.inviter_endpoint_id {
        return Err(PairingError::Invalid(
            "cannot pair a node with itself".into(),
        ));
    }
    if roles
        .iter()
        .any(|role| !invitation.requested_roles.contains(role))
    {
        return Err(PairingError::Invalid(
            "acceptance exceeds invited roles".into(),
        ));
    }
    Ok(())
}

fn invitation_digest(invitation: &TrustInvitation) -> Result<[u8; 32], PairingError> {
    let bytes = serde_json::to_vec(invitation)?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(hasher.finalize().into())
}

fn unsigned_invitation_bytes(invitation: &TrustInvitation) -> Result<Vec<u8>, PairingError> {
    let unsigned = UnsignedInvitation {
        protocol_version: invitation.protocol_version,
        trust_group_id: &invitation.trust_group_id,
        membership_epoch: invitation.membership_epoch,
        inviter_device_id: &invitation.inviter_device_id,
        inviter_endpoint_id: &invitation.inviter_endpoint_id,
        inviter_address_ticket: &invitation.inviter_address_ticket,
        inviter_signing_public_key_b64: &invitation.inviter_signing_public_key_b64,
        inviter_roles: &invitation.inviter_roles,
        requested_roles: &invitation.requested_roles,
        issued_at_ms: invitation.issued_at_ms,
        expires_at_ms: invitation.expires_at_ms,
        nonce_b64: &invitation.nonce_b64,
    };
    Ok(serde_json::to_vec(&unsigned)?)
}

fn unsigned_acceptance_bytes(acceptance: &TrustAcceptance) -> Result<Vec<u8>, PairingError> {
    let unsigned = UnsignedAcceptance {
        protocol_version: acceptance.protocol_version,
        trust_group_id: &acceptance.trust_group_id,
        membership_epoch: acceptance.membership_epoch,
        accepter_device_id: &acceptance.accepter_device_id,
        accepter_endpoint_id: &acceptance.accepter_endpoint_id,
        accepter_signing_public_key_b64: &acceptance.accepter_signing_public_key_b64,
        accepter_roles: &acceptance.accepter_roles,
        invitation_digest_b64: &acceptance.invitation_digest_b64,
        accepted_at_ms: acceptance.accepted_at_ms,
    };
    Ok(serde_json::to_vec(&unsigned)?)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode_b64(value: &str) -> Result<Vec<u8>, PairingError> {
    base64::engine::general_purpose::STANDARD
        .decode(value)
        .map_err(|e| PairingError::Invalid(format!("base64: {e}")))
}

/// Encode an invitation for explicit private-file transfer. Do not log ticket bytes.
pub fn encode_ticket(invitation: &TrustInvitation) -> Result<String, PairingError> {
    let json = serde_json::to_vec(invitation)?;
    Ok(format!("pharos-trust1:{}", b64(&json)))
}

pub fn decode_ticket(ticket: &str) -> Result<TrustInvitation, PairingError> {
    let rest = ticket
        .strip_prefix("pharos-trust1:")
        .ok_or_else(|| PairingError::Invalid("ticket prefix".into()))?;
    let json = decode_b64(rest)?;
    Ok(serde_json::from_slice(&json)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invitation_for(signing: &SigningKey) -> TrustInvitation {
        issue_invitation(
            signing,
            IssueInvitationArgs {
                trust_group_id: "tg-admission",
                membership_epoch: 1,
                inviter_device_id: "inviter",
                inviter_endpoint_id: "inviter-endpoint",
                inviter_address_ticket: "address",
                inviter_roles: vec!["controller".into()],
                requested_roles: vec!["host".into(), "replica".into()],
                lifetime_ms: 60_000,
            },
        )
        .unwrap()
    }

    #[test]
    fn signed_future_invitation_cannot_be_used_before_issuance() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let mut invitation = invitation_for(&issuer);
        invitation.issued_at_ms = now_ms() + 60_000;
        invitation.expires_at_ms = invitation.issued_at_ms + 60_000;
        invitation.signature_b64 = b64(&issuer
            .sign(&unsigned_invitation_bytes(&invitation).unwrap())
            .to_bytes());
        assert!(
            accept_invitation(
                &invitation,
                &receiver,
                "receiver",
                "receiver-endpoint",
                vec!["host".into()]
            )
            .is_err(),
            "future-issued invitation must not authorize pairing now"
        );
    }

    #[test]
    fn signed_acceptance_time_must_be_inside_invitation_and_not_in_the_future() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let invitation = invitation_for(&issuer);
        let valid = accept_invitation(
            &invitation,
            &receiver,
            "receiver",
            "receiver-endpoint",
            vec!["host".into()],
        )
        .unwrap();
        verify_acceptance(&invitation, &valid).unwrap();
        for timestamp in [
            invitation.issued_at_ms - 1,
            invitation.expires_at_ms,
            invitation.expires_at_ms + 1,
            now_ms() + 30_000,
        ] {
            let mut acceptance = valid.clone();
            acceptance.accepted_at_ms = timestamp;
            acceptance.signature_b64 = b64(&receiver
                .sign(&unsigned_acceptance_bytes(&acceptance).unwrap())
                .to_bytes());
            assert!(
                verify_acceptance(&invitation, &acceptance).is_err(),
                "correctly signed out-of-window acceptance time {timestamp} was admitted"
            );
        }
    }

    #[test]
    fn signed_acceptance_cannot_select_another_protocol_version() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let invite = invitation_for(&issuer);
        let mut acceptance = accept_invitation(
            &invite,
            &receiver,
            "receiver",
            "receiver-endpoint",
            vec!["host".into()],
        )
        .unwrap();
        acceptance.protocol_version = 99;
        acceptance.signature_b64 = b64(&receiver
            .sign(&unsigned_acceptance_bytes(&acceptance).unwrap())
            .to_bytes());
        assert!(verify_acceptance(&invite, &acceptance).is_err());
    }

    #[test]
    fn correctly_signed_acceptance_cannot_escalate_requested_roles() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let invite = invitation_for(&issuer);
        let mut acceptance = accept_invitation(
            &invite,
            &receiver,
            "receiver",
            "receiver-endpoint",
            vec!["host".into()],
        )
        .unwrap();
        acceptance.accepter_roles.push("controller".into());
        acceptance.signature_b64 = b64(&receiver
            .sign(&unsigned_acceptance_bytes(&acceptance).unwrap())
            .to_bytes());
        assert!(verify_acceptance(&invite, &acceptance).is_err());
    }

    #[test]
    fn acceptance_creation_refuses_self_pairing_and_role_escalation() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let invite = invitation_for(&issuer);
        assert!(
            accept_invitation(
                &invite,
                &receiver,
                "receiver",
                "receiver-endpoint",
                vec!["controller".into()]
            )
            .is_err()
        );
        assert!(
            accept_invitation(
                &invite,
                &receiver,
                "inviter",
                "receiver-endpoint",
                vec!["host".into()]
            )
            .is_err()
        );
        assert!(
            accept_invitation(
                &invite,
                &receiver,
                "receiver",
                "inviter-endpoint",
                vec!["host".into()]
            )
            .is_err()
        );
    }

    #[test]
    fn signed_invitation_requires_controller_identity_nonce_and_usable_role_grants() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let valid = invitation_for(&issuer);
        let mut cases = Vec::new();
        let mut value = valid.clone();
        value.inviter_roles = vec!["host".into()];
        cases.push(value);
        let mut value = valid.clone();
        value.requested_roles.clear();
        cases.push(value);
        let mut value = valid.clone();
        value.requested_roles.push("host".into());
        cases.push(value);
        let mut value = valid.clone();
        value.inviter_device_id = " ".into();
        cases.push(value);
        let mut value = valid.clone();
        value.nonce_b64 = b64(b"short");
        cases.push(value);
        let mut value = valid.clone();
        value.expires_at_ms = value.issued_at_ms;
        cases.push(value);
        for mut invitation in cases {
            invitation.signature_b64 = b64(&issuer
                .sign(&unsigned_invitation_bytes(&invitation).unwrap())
                .to_bytes());
            assert!(
                accept_invitation(
                    &invitation,
                    &receiver,
                    "receiver",
                    "receiver-endpoint",
                    vec!["host".into()]
                )
                .is_err()
            );
        }
        let mut accepted = accept_invitation(
            &valid,
            &receiver,
            "receiver",
            "receiver-endpoint",
            vec!["host".into()],
        )
        .unwrap();
        accepted.accepter_device_id = valid.inviter_device_id.clone();
        accepted.signature_b64 = b64(&receiver
            .sign(&unsigned_acceptance_bytes(&accepted).unwrap())
            .to_bytes());
        assert!(verify_acceptance(&valid, &accepted).is_err());
    }

    #[test]
    fn pairing_json_is_closed_and_invitation_lifetime_cannot_overflow() {
        let issuer = SigningKey::generate(&mut rand::rngs::OsRng);
        let valid = invitation_for(&issuer);
        let mut json = serde_json::to_value(&valid).unwrap();
        json["unreviewedPermission"] = serde_json::json!(true);
        assert!(serde_json::from_value::<TrustInvitation>(json).is_err());
        let receiver = SigningKey::generate(&mut rand::rngs::OsRng);
        let accepted = accept_invitation(
            &valid,
            &receiver,
            "receiver",
            "receiver-endpoint",
            vec!["host".into()],
        )
        .unwrap();
        let mut json = serde_json::to_value(&accepted).unwrap();
        json["unreviewedPermission"] = serde_json::json!(true);
        assert!(serde_json::from_value::<TrustAcceptance>(json).is_err());
        for lifetime_ms in [i64::MAX, 0, -1] {
            assert!(
                issue_invitation(
                    &issuer,
                    IssueInvitationArgs {
                        trust_group_id: "group",
                        membership_epoch: 1,
                        inviter_device_id: "owner",
                        inviter_endpoint_id: "endpoint",
                        inviter_address_ticket: "address",
                        inviter_roles: vec!["controller".into()],
                        requested_roles: vec!["host".into()],
                        lifetime_ms,
                    }
                )
                .is_err()
            );
        }
    }

    #[test]
    fn invite_accept_roundtrip() {
        let inviter = SigningKey::generate(&mut rand::rngs::OsRng);
        let accepter = SigningKey::generate(&mut rand::rngs::OsRng);
        let invitation = issue_invitation(
            &inviter,
            IssueInvitationArgs {
                trust_group_id: "tg-1",
                membership_epoch: 1,
                inviter_device_id: "dev-inviter",
                inviter_endpoint_id: "endpoint-inviter",
                inviter_address_ticket: "ticket-inviter",
                inviter_roles: vec!["controller".into(), "host".into()],
                requested_roles: vec!["host".into(), "replica".into()],
                lifetime_ms: 60_000,
            },
        )
        .unwrap();
        let ticket = encode_ticket(&invitation).unwrap();
        let parsed = decode_ticket(&ticket).unwrap();
        assert_eq!(parsed.trust_group_id, "tg-1");
        let acceptance = accept_invitation(
            &parsed,
            &accepter,
            "dev-accepter",
            "endpoint-accepter",
            vec!["host".into(), "replica".into()],
        )
        .unwrap();
        verify_acceptance(&parsed, &acceptance).unwrap();
    }
}
