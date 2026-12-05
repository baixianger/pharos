//! Local HITL grant validation. This module mounts no endpoint: a future
//! authenticated owner bridge must construct its context from verified identity,
//! never from caller-supplied tenant/principal strings.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::{fs::OpenOptions, os::unix::fs::{MetadataExt, OpenOptionsExt}};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HitlGrant {
    pub grant_id: String,
    pub revision: u64,
    pub enabled: bool,
    pub expires_at: u64,
    pub tenant: String,
    pub channel: String,
    pub node_id: String,
    pub session_ref: String,
    /// Local-only mapping; never publish this grant document to a server.
    pub session_id: String,
    pub owner_principal: String,
    pub capabilities: Vec<HitlCapability>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HitlCapability {
    #[serde(rename = "hitl.read")]
    HitlRead,
    #[serde(rename = "hitl.answer")]
    HitlAnswer,
    #[serde(rename = "hitl.server_durable_transit")]
    HitlServerDurableTransit,
    #[serde(rename = "hitl.server_ephemeral_transit")]
    HitlServerEphemeralTransit,
}

/// All fields must be authenticated/bound by the local bridge, not accepted as
/// authority solely because a remote request claims them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HitlBinding {
    pub grant_id: String,
    pub revision: u64,
    pub tenant: String,
    pub channel: String,
    pub node_id: String,
    pub session_ref: String,
    pub owner_principal: String,
}

pub struct LocalHitlGrants {
    path: PathBuf,
    node_id: String,
    enrollment: Option<(String, PathBuf, Vec<u8>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionKind {
    Approval,
    Question,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueInteractionRef {
    pub kind: &'static str,
    pub id: String,
    pub revision: u64,
    pub fingerprint: String,
}

/// Local inspection result; it must be sent only to an authorized owner and
/// must never be persisted as a hosted card. Native correlation is redacted.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "card", rename_all = "camelCase")]
pub enum OwnerCard {
    Approval(crate::services::PendingApprovalView),
    Question(crate::services::QuestionView),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationStatus {
    Pending,
    Applying,
    Unconfirmed,
    Acknowledged,
    Withdrawn,
    Unknown,
    Rejected,
}

pub enum OwnerAnswer {
    Approval(crate::services::ResolveApprovalDecisionRequest),
    Question(crate::services::ResolveQuestionRequest),
}

// Normalize only the authenticated owner projection, never the provider DTO.
// Typed QuestionOption defines None as false; preserve true without redaction.
fn normalize_owner_approval(kind: &mut pharos_api::ApprovalKind) {
    if let pharos_api::ApprovalKind::StructuredQuestionnaire { questions, .. } = kind {
        for question in questions {
            question.is_secret = Some(question.is_secret());
        }
    }
}
impl OwnerCard {
    pub fn operation_status(&self, operation: &str) -> OperationStatus {
        let (found, delivery) = match self {
            Self::Approval(card) => (&card.operation_id, &card.delivery_state),
            Self::Question(card) => (&card.operation_id, &card.delivery_state),
        };
        if found.as_deref() != Some(operation) {
            return OperationStatus::Unknown;
        }
        match delivery {
            Some(pharos_hitl::NativeDelivery::Pending) => OperationStatus::Pending,
            Some(pharos_hitl::NativeDelivery::Dispatching) => OperationStatus::Applying,
            Some(pharos_hitl::NativeDelivery::SentUnconfirmed) => OperationStatus::Unconfirmed,
            Some(pharos_hitl::NativeDelivery::Acknowledged) => OperationStatus::Acknowledged,
            Some(pharos_hitl::NativeDelivery::Withdrawn) => OperationStatus::Withdrawn,
            _ => OperationStatus::Unknown,
        }
    }
}
impl LocalHitlGrants {
    fn opaque_interaction(grant: &HitlGrant, kind: InteractionKind, native_id: &str) -> String {
        let kind = match kind {
            InteractionKind::Approval => "approval",
            InteractionKind::Question => "question",
        };
        let data = serde_json::to_vec(&(
            "pharos-hitl-ref-v1",
            &grant.grant_id,
            &grant.session_ref,
            kind,
            native_id,
        ))
        .expect("serialize string tuple");
        format!("{:x}", Sha256::digest(data))
    }
    pub fn new(path: impl Into<PathBuf>, node_id: impl Into<String>) -> Result<Self, &'static str> {
        let path = path.into();
        if !path.is_absolute() {
            return Err("grant path must be absolute");
        }
        let node_id = node_id.into();
        if node_id.is_empty() {
            return Err("node identity required");
        }
        Ok(Self {
            path,
            node_id,
            enrollment: None,
        })
    }
    fn with_enrollment(
        path: PathBuf,
        binding: &crate::node_directory_mapping::VerifiedEnrollment,
    ) -> Result<Self, &'static str> {
        let mut result = Self::new(path, binding.node_id.clone())?;
        result.enrollment = Some((
            binding.tenant_id.clone(),
            binding.device_path.clone(),
            binding.device_snapshot.clone(),
        ));
        Ok(result)
    }
    /// Reads only a regular, single-link, owner-owned private file and checks
    /// exact scope and independent capability on every invocation.
    pub fn authorize(
        &self,
        binding: &HitlBinding,
        capability: HitlCapability,
    ) -> Result<HitlGrant, &'static str> {
        if binding.node_id != self.node_id {
            return Err("node identity mismatch");
        }
        if let Some((tenant, path, snapshot)) = &self.enrollment {
            if &binding.tenant != tenant
                || read_private_bytes(path).ok().as_deref() != Some(snapshot.as_slice())
            {
                return Err("enrollment changed");
            }
        }
        let grant = read_private(&self.path)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "invalid clock")?
            .as_secs();
        let ids = [
            &grant.grant_id,
            &grant.tenant,
            &grant.channel,
            &grant.node_id,
            &grant.session_ref,
            &grant.session_id,
            &grant.owner_principal,
        ];
        if ids
            .iter()
            .any(|s| s.is_empty() || s.len() > 512 || s.contains(['\r', '\n']))
            || grant.revision == 0
            || !grant.enabled
            || grant.expires_at <= now
            || grant.capabilities.is_empty()
            || grant.capabilities.len() > 4
            || grant
                .capabilities
                .iter()
                .enumerate()
                .any(|(i, capability)| grant.capabilities[..i].contains(capability))
            || !grant.capabilities.contains(&capability)
            || grant.grant_id != binding.grant_id
            || grant.revision != binding.revision
            || grant.tenant != binding.tenant
            || grant.channel != binding.channel
            || grant.node_id != binding.node_id
            || grant.session_ref != binding.session_ref
            || grant.owner_principal != binding.owner_principal
        {
            return Err("HITL grant denied");
        }
        Ok(grant)
    }
    /// Recheck immediately before provider effect. Target changes or revocation
    /// fail closed; no refresh may silently switch the underlying Session.
    pub fn recheck(
        &self,
        binding: &HitlBinding,
        capability: HitlCapability,
        captured: &HitlGrant,
    ) -> Result<(), &'static str> {
        if &self.authorize(binding, capability)? != captured {
            return Err("HITL grant changed");
        }
        Ok(())
    }

    /// A caller must already have authenticated the owner principal through a
    /// trusted transport. No server or browser route is mounted here.
    pub async fn inspect(
        &self,
        state: &crate::state::NodeState,
        binding: &HitlBinding,
        kind: InteractionKind,
        id: &str,
    ) -> Result<OwnerCard, &'static str> {
        let captured = self.authorize(binding, HitlCapability::HitlRead)?;
        if id.is_empty() || id.len() > 512 {
            return Err("invalid interaction");
        }
        let card = match kind {
            InteractionKind::Approval => {
                let cards = state
                    .approvals
                    .list_all_for_owner(captured.session_id.clone())
                    .await
                    .map_err(|_| "interaction unavailable")?;
                let mut card = cards
                    .into_iter()
                    .find(|card| Self::opaque_interaction(&captured, kind, &card.approval_id) == id)
                    .ok_or("interaction unavailable")?;
                normalize_owner_approval(&mut card.kind);
                card.approval_id = id.to_owned();
                card.session_id = binding.session_ref.clone();
                card.native = pharos_api::NativeRef::legacy("redacted");
                OwnerCard::Approval(card)
            }
            InteractionKind::Question => {
                let cards = state
                    .questions
                    .list_all_for_owner(captured.session_id.clone())
                    .await
                    .map_err(|_| "interaction unavailable")?;
                let mut card = cards
                    .into_iter()
                    .find(|card| Self::opaque_interaction(&captured, kind, &card.request_id) == id)
                    .ok_or("interaction unavailable")?;
                card.request_id = id.to_owned();
                card.session_id = binding.session_ref.clone();
                card.native = pharos_api::NativeRef::legacy("redacted");
                OwnerCard::Question(card)
            }
        };
        self.recheck(binding, HitlCapability::HitlRead, &captured)?;
        Ok(card)
    }

    /// Only opaque identifiers and card fences leave the Node on discovery.
    pub async fn references(
        &self,
        state: &crate::state::NodeState,
        binding: &HitlBinding,
    ) -> Result<Vec<OpaqueInteractionRef>, &'static str> {
        let captured = self.authorize(binding, HitlCapability::HitlRead)?;
        let mut out = Vec::new();
        for card in state
            .approvals
            .list_pending(Some(captured.session_id.clone()))
            .await
            .map_err(|_| "interactions unavailable")?
        {
            if let (Some(revision), Some(fingerprint)) = (card.revision, card.fingerprint) {
                out.push(OpaqueInteractionRef {
                    kind: "approval",
                    id: Self::opaque_interaction(
                        &captured,
                        InteractionKind::Approval,
                        &card.approval_id,
                    ),
                    revision,
                    fingerprint,
                });
            }
        }
        for card in state
            .questions
            .list_pending(Some(captured.session_id.clone()))
            .await
            .map_err(|_| "interactions unavailable")?
        {
            if let (Some(revision), Some(fingerprint)) = (card.revision, card.fingerprint) {
                out.push(OpaqueInteractionRef {
                    kind: "question",
                    id: Self::opaque_interaction(
                        &captured,
                        InteractionKind::Question,
                        &card.request_id,
                    ),
                    revision,
                    fingerprint,
                });
            }
        }
        self.recheck(binding, HitlCapability::HitlRead, &captured)?;
        Ok(out)
    }

    pub async fn lookup_operation(
        &self,
        state: &crate::state::NodeState,
        binding: &HitlBinding,
        kind: InteractionKind,
        id: &str,
        operation: &str,
    ) -> Result<OperationStatus, &'static str> {
        if operation.is_empty() || operation.len() > 128 {
            return Err("invalid operation");
        }
        let captured = self.authorize(binding, HitlCapability::HitlRead)?;
        let rejected =
            match kind {
                InteractionKind::Approval => {
                    let cards = state
                        .approvals
                        .list_all_for_owner(captured.session_id.clone())
                        .await
                        .map_err(|_| "interaction unavailable")?;
                    match cards.into_iter().find(|card| {
                        Self::opaque_interaction(&captured, kind, &card.approval_id) == id
                    }) {
                        Some(card) => state
                            .approvals
                            .rejected_native(&captured.session_id, &card.approval_id, operation)
                            .await
                            .map_err(|_| "interaction unavailable")?,
                        None => false,
                    }
                }
                InteractionKind::Question => {
                    let cards = state
                        .questions
                        .list_all_for_owner(captured.session_id.clone())
                        .await
                        .map_err(|_| "interaction unavailable")?;
                    match cards.into_iter().find(|card| {
                        Self::opaque_interaction(&captured, kind, &card.request_id) == id
                    }) {
                        Some(card) => state
                            .questions
                            .rejected_native(&captured.session_id, &card.request_id, operation)
                            .await
                            .map_err(|_| "interaction unavailable")?,
                        None => false,
                    }
                }
            };
        self.recheck(binding, HitlCapability::HitlRead, &captured)?;
        if rejected {
            return Ok(OperationStatus::Rejected);
        }
        Ok(self
            .inspect(state, binding, kind, id)
            .await?
            .operation_status(operation))
    }

    /// Called only by the authenticated owner transport. Each transit mode
    /// requires its own explicit local grant, independently of read and answer.
    pub async fn answer(
        &self,
        state: &crate::state::NodeState,
        binding: &HitlBinding,
        opaque_id: &str,
        answer: OwnerAnswer,
        transit: HitlCapability,
    ) -> crate::error::ApiResult<OperationStatus> {
        use crate::error::ApiError;
        let denied = || ApiError::Web {
            status: axum::http::StatusCode::FORBIDDEN,
            code: "forbidden",
            message: "HITL authorization denied.".into(),
            field: None,
        };
        let authorized = self
            .authorize(binding, HitlCapability::HitlAnswer)
            .and_then(|grant| {
                if !matches!(
                    transit,
                    HitlCapability::HitlServerDurableTransit
                        | HitlCapability::HitlServerEphemeralTransit
                ) {
                    return Err("invalid transit mode");
                }
                self.recheck(binding, HitlCapability::HitlRead, &grant)?;
                self.recheck(binding, transit, &grant)?;
                Ok(grant)
            });
        let captured = match authorized {
            Ok(grant) => grant,
            Err(_) => {
                // Only an authenticated, read-authorized owner may create a scoped
                // pre-effect receipt. A missing read grant remains unknown.
                if let Ok(grant) = self.authorize(binding, HitlCapability::HitlRead) {
                    match &answer {
                        OwnerAnswer::Approval(body) => {
                            if let (Some(op), Some(rev), Some(fp)) =
                                (&body.operation_id, body.revision, &body.fingerprint)
                            {
                                if let Ok(cards) = state
                                    .approvals
                                    .list_all_for_owner(grant.session_id.clone())
                                    .await
                                {
                                    if let Some(card) = cards.into_iter().find(|c| {
                                        Self::opaque_interaction(
                                            &grant,
                                            InteractionKind::Approval,
                                            &c.approval_id,
                                        ) == opaque_id
                                    }) {
                                        if self
                                            .recheck(binding, HitlCapability::HitlRead, &grant)
                                            .is_ok()
                                        {
                                            let _ = state
                                                .approvals
                                                .reject_without_dispatch(
                                                    &grant.session_id,
                                                    &card.approval_id,
                                                    op,
                                                    rev,
                                                    fp,
                                                )
                                                .await;
                                        }
                                    }
                                }
                            }
                        }
                        OwnerAnswer::Question(body) => {
                            if let (Some(op), Some(rev), Some(fp)) =
                                (&body.operation_id, body.revision, &body.fingerprint)
                            {
                                if let Ok(cards) = state
                                    .questions
                                    .list_all_for_owner(grant.session_id.clone())
                                    .await
                                {
                                    if let Some(card) = cards.into_iter().find(|c| {
                                        Self::opaque_interaction(
                                            &grant,
                                            InteractionKind::Question,
                                            &c.request_id,
                                        ) == opaque_id
                                    }) {
                                        if self
                                            .recheck(binding, HitlCapability::HitlRead, &grant)
                                            .is_ok()
                                        {
                                            let _ = state
                                                .questions
                                                .reject_without_dispatch(
                                                    &grant.session_id,
                                                    &card.request_id,
                                                    op,
                                                    rev,
                                                    fp,
                                                )
                                                .await;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                return Err(denied());
            }
        };
        let guard = || {
            self.recheck(binding, HitlCapability::HitlAnswer, &captured)
                .is_ok()
                && self
                    .recheck(binding, HitlCapability::HitlRead, &captured)
                    .is_ok()
                && self.recheck(binding, transit, &captured).is_ok()
        };
        let delivery = match answer {
            OwnerAnswer::Approval(mut body) => {
                let cards = state
                    .approvals
                    .list_all_for_owner(captured.session_id.clone())
                    .await?;
                let raw = cards
                    .into_iter()
                    .find(|card| {
                        Self::opaque_interaction(
                            &captured,
                            InteractionKind::Approval,
                            &card.approval_id,
                        ) == opaque_id
                    })
                    .ok_or_else(denied)?;
                let secret = matches!(&raw.kind, pharos_api::ApprovalKind::StructuredQuestionnaire { questions, .. } if questions.iter().any(|q| q.is_secret()));
                if secret && transit != HitlCapability::HitlServerEphemeralTransit {
                    return Err(denied());
                }
                body.approval_id = raw.approval_id;
                crate::router::resolve_approval_core(
                    state,
                    captured.session_id.clone(),
                    body,
                    Some(&guard),
                )
                .await
                .map_err(|error| {
                    if transit == HitlCapability::HitlServerEphemeralTransit {
                        denied()
                    } else {
                        error
                    }
                })?
                .0
                .delivery_state
            }
            OwnerAnswer::Question(body) => {
                let cards = state
                    .questions
                    .list_all_for_owner(captured.session_id.clone())
                    .await?;
                let raw = cards
                    .into_iter()
                    .find(|card| {
                        Self::opaque_interaction(
                            &captured,
                            InteractionKind::Question,
                            &card.request_id,
                        ) == opaque_id
                    })
                    .ok_or_else(denied)?;
                let secret = raw.questions.iter().any(|q| q.is_secret());
                if (secret && transit != HitlCapability::HitlServerEphemeralTransit)
                    || (transit == HitlCapability::HitlServerEphemeralTransit
                        && body.notes.is_some())
                {
                    return Err(denied());
                }
                crate::questions::resolve_question_core(
                    state,
                    captured.session_id.clone(),
                    raw.request_id,
                    body,
                    Some(&guard),
                )
                .await
                .map_err(|error| {
                    if transit == HitlCapability::HitlServerEphemeralTransit {
                        denied()
                    } else {
                        error
                    }
                })?
                .0
                .0
                .delivery_state
            }
        };
        if delivery == Some(pharos_hitl::NativeDelivery::Acknowledged) {
            let state = state.clone();
            let session_id = captured.session_id;
            tokio::spawn(async move {
                crate::services::session_queue_worker::drain_node_if_ready(&state, &session_id)
                    .await;
            });
        }
        Ok(match delivery {
            Some(pharos_hitl::NativeDelivery::Pending) => OperationStatus::Pending,
            Some(pharos_hitl::NativeDelivery::Dispatching) => OperationStatus::Applying,
            Some(pharos_hitl::NativeDelivery::SentUnconfirmed) => OperationStatus::Unconfirmed,
            Some(pharos_hitl::NativeDelivery::Acknowledged) => OperationStatus::Acknowledged,
            Some(pharos_hitl::NativeDelivery::Withdrawn) => OperationStatus::Withdrawn,
            _ => OperationStatus::Unknown,
        })
    }
}
fn read_private(path: &Path) -> Result<HitlGrant, &'static str> {
    serde_json::from_slice(&read_private_bytes(path)?).map_err(|_| "invalid HITL grant")
}
/// Read bounded, owner-only configuration without following symlinks.
pub fn read_private_bytes(path: &Path) -> Result<Vec<u8>, &'static str> {
    if !path.is_absolute() {
        return Err("private path must be absolute");
    }
    #[cfg(unix)]
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "cannot read HITL grant")?;
    #[cfg(windows)]
    let file = pharos_platform::open_private_file(path)
        .map_err(|_| "cannot read HITL grant")?;
    let meta = file.metadata().map_err(|_| "cannot inspect HITL grant")?;
    #[cfg(unix)]
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > 65536
    {
        return Err("insecure HITL grant");
    }
    #[cfg(windows)]
    if meta.len() > 65536 {
        return Err("insecure HITL grant");
    }
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read HITL grant")?;
    if bytes.len() > 65536 {
        return Err("HITL grant too large");
    }
    Ok(bytes)
}

#[cfg(all(test, windows))]
mod windows_private_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_private_file_and_refuses_oversized_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grant.json");
        let mut file = pharos_platform::create_private_file(&path).unwrap();
        file.write_all(b"private").unwrap();
        assert_eq!(read_private_bytes(&path).unwrap(), b"private");
        file.write_all(&vec![0; 65536]).unwrap();
        assert!(read_private_bytes(&path).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    fn grant() -> HitlGrant {
        HitlGrant {
            grant_id: "g".into(),
            revision: 1,
            enabled: true,
            expires_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 3600,
            tenant: "tenant".into(),
            channel: "channel".into(),
            node_id: "fixture".into(),
            session_ref: "opaque".into(),
            session_id: "local-session".into(),
            owner_principal: "owner".into(),
            capabilities: vec![HitlCapability::HitlRead],
        }
    }
    fn binding() -> HitlBinding {
        HitlBinding {
            grant_id: "g".into(),
            revision: 1,
            tenant: "tenant".into(),
            channel: "channel".into(),
            node_id: "fixture".into(),
            session_ref: "opaque".into(),
            owner_principal: "owner".into(),
        }
    }
    fn write(path: &Path, g: &HitlGrant) {
        #[cfg(windows)]
        if !path.exists() {
            pharos_platform::create_private_file(path).unwrap();
        }
        std::fs::write(path, serde_json::to_vec(g).unwrap()).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[test]
    fn grant_requires_exact_scope_capability_and_target_pin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grant.json");
        let mut grant = grant();
        write(&path, &grant);
        let authority = LocalHitlGrants::new(path.clone(), "fixture").unwrap();
        let b = binding();
        let captured = authority.authorize(&b, HitlCapability::HitlRead).unwrap();
        let other_node = LocalHitlGrants::new(path.clone(), "different-node").unwrap();
        assert!(other_node.authorize(&b, HitlCapability::HitlRead).is_err());
        assert!(authority.authorize(&b, HitlCapability::HitlAnswer).is_err());
        let mut wrong = b.clone();
        wrong.tenant = "other".into();
        assert!(
            authority
                .authorize(&wrong, HitlCapability::HitlRead)
                .is_err()
        );
        let mut wrong = b.clone();
        wrong.owner_principal = "other".into();
        assert!(
            authority
                .authorize(&wrong, HitlCapability::HitlRead)
                .is_err()
        );
        grant.session_id = "different-local-session".into();
        write(&path, &grant);
        assert!(
            authority
                .recheck(&b, HitlCapability::HitlRead, &captured)
                .is_err()
        );
        grant.enabled = false;
        write(&path, &grant);
        assert!(authority.authorize(&b, HitlCapability::HitlRead).is_err());
    }
    #[test]
    fn ephemeral_transit_is_a_separate_expiring_capability() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grant.json");
        let mut value = grant();
        value.capabilities.extend([
            HitlCapability::HitlAnswer,
            HitlCapability::HitlServerDurableTransit,
        ]);
        write(&path, &value);
        let authority = LocalHitlGrants::new(path.clone(), "fixture").unwrap();
        assert!(
            authority
                .authorize(&binding(), HitlCapability::HitlServerEphemeralTransit)
                .is_err()
        );
        value
            .capabilities
            .push(HitlCapability::HitlServerEphemeralTransit);
        write(&path, &value);
        let captured = authority
            .authorize(&binding(), HitlCapability::HitlServerEphemeralTransit)
            .unwrap();
        value.expires_at = 1;
        write(&path, &value);
        assert!(
            authority
                .recheck(
                    &binding(),
                    HitlCapability::HitlServerEphemeralTransit,
                    &captured
                )
                .is_err()
        );
    }
    #[cfg(unix)]
    #[test]
    fn expired_or_public_grants_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grant.json");
        let mut grant = grant();
        grant.expires_at = 1;
        write(&path, &grant);
        let authority = LocalHitlGrants::new(path.clone(), "fixture").unwrap();
        assert!(
            authority
                .authorize(&binding(), HitlCapability::HitlRead)
                .is_err()
        );
        grant.expires_at = u64::MAX;
        write(&path, &grant);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            authority
                .authorize(&binding(), HitlCapability::HitlRead)
                .is_err()
        );
    }
    #[test]
    fn opaque_reference_does_not_contain_native_identity() {
        let g = grant();
        let value = LocalHitlGrants::opaque_interaction(
            &g,
            InteractionKind::Approval,
            "native:private-session:request",
        );
        assert_eq!(value.len(), 64);
        assert!(!value.contains("private-session"));
        assert_ne!(
            value,
            LocalHitlGrants::opaque_interaction(
                &g,
                InteractionKind::Question,
                "native:private-session:request"
            )
        );
    }

    #[tokio::test]
    async fn scoped_owner_inspection_redacts_native_and_read_does_not_grant_answer() {
        let dir = tempfile::tempdir().unwrap();
        let identity = pharos_mesh::MeshNodeIdentity {
            device_id: "fixture".into(),
            display_name: "Fixture".into(),
            trust_group_id: "fixture".into(),
            membership_epoch: 1,
            signing_public_key_b64: "fixture".into(),
            roles: vec!["workbench".into()],
        };
        let state = crate::node::build_node_state(crate::node::NodeOptions {
            data_dir: dir.path().into(),
            identity,
            session_adapter: crate::services::SessionAdapterChoice::None,
        })
        .unwrap();
        let mut native = pharos_api::NativeRef::new(
            pharos_api::Provider::Dsh,
            pharos_api::Transport::EventWaterfall,
            "approval/request",
        );
        native.state = Some("synthetic-native-secret".into());
        state
            .approvals
            .record(pharos_api::ApprovalRequest {
                approval_id: "native-private-id".into(),
                session_id: "local-session".into(),
                native,
                kind: pharos_api::ApprovalKind::ToolPermission {
                    tool_name: "shell".into(),
                    params: serde_json::json!({"command":"private command"}),
                    explanation: None,
                },
                available_choices: Some(vec!["rejected".into()]),
            })
            .await
            .unwrap();
        let path = dir.path().join("grant.json");
        write(&path, &grant());
        let authority = LocalHitlGrants::new(path.clone(), "fixture").unwrap();
        let b = binding();
        let refs = authority.references(&state, &b).await.unwrap();
        assert_eq!(refs.len(), 1);
        let ref_id = &refs[0].id;
        let shown = serde_json::to_string(
            &authority
                .inspect(&state, &b, InteractionKind::Approval, ref_id)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(!shown.contains("native-private-id"));
        assert!(!shown.contains("local-session"));
        assert!(!shown.contains("synthetic-native-secret"));
        let body = crate::services::ResolveApprovalDecisionRequest {
            approval_id: ref_id.clone(),
            revision: Some(refs[0].revision),
            fingerprint: Some(refs[0].fingerprint.clone()),
            operation_id: Some("op".into()),
            decision: pharos_hitl::StoredDecision::Rejected,
            questionnaire_answers: None,
        };
        assert!(
            authority
                .answer(
                    &state,
                    &b,
                    ref_id,
                    OwnerAnswer::Approval(body),
                    HitlCapability::HitlServerDurableTransit
                )
                .await
                .is_err()
        );
        assert_eq!(
            authority
                .lookup_operation(&state, &b, InteractionKind::Approval, ref_id, "op")
                .await
                .unwrap(),
            OperationStatus::Rejected
        );
        assert_eq!(
            state
                .approvals
                .get("native-private-id")
                .await
                .unwrap()
                .unwrap()
                .state,
            "pending"
        );
    }
}

/// Explicit opt-in loopback bridge. The caller must wrap this router in the
/// Node owner bearer authentication layer before serving it.
pub fn owner_bridge(
    state: crate::state::NodeState,
    grant_path: PathBuf,
    node_id: String,
) -> Result<axum::Router, &'static str> {
    use axum::{Router, routing::post};
    let authority = std::sync::Arc::new(LocalHitlGrants::new(grant_path, node_id)?);
    Ok(Router::new()
        .route("/api/v1/node/hitl/bridge", post(owner_bridge_request))
        .with_state((state, authority)))
}

/// Production bridge pins the current verified enrollment as well as the grant.
pub fn owner_bridge_scoped(
    state: crate::state::NodeState,
    grant_path: PathBuf,
    binding: &crate::node_directory_mapping::VerifiedEnrollment,
) -> Result<axum::Router, &'static str> {
    use axum::{Router, routing::post};
    let authority = std::sync::Arc::new(LocalHitlGrants::with_enrollment(grant_path, binding)?);
    Ok(Router::new()
        .route("/api/v1/node/hitl/bridge", post(owner_bridge_request))
        .with_state((state, authority)))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BridgeRequest {
    binding: HitlBinding,
    action: String,
    kind: Option<String>,
    interaction_id: Option<String>,
    operation_id: Option<String>,
    answer: Option<serde_json::Value>,
    transit_mode: Option<String>,
}

async fn owner_bridge_request(
    axum::extract::State((node, authority)): axum::extract::State<(
        crate::state::NodeState,
        std::sync::Arc<LocalHitlGrants>,
    )>,
    axum::Json(req): axum::Json<BridgeRequest>,
) -> Result<axum::Json<serde_json::Value>, crate::error::ApiError> {
    use crate::error::ApiError;
    let denied = || ApiError::Web {
        status: axum::http::StatusCode::FORBIDDEN,
        code: "forbidden",
        message: "HITL authorization denied.".into(),
        field: None,
    };
    if req.action == "references" {
        return authority
            .references(&node, &req.binding)
            .await
            .map(|v| axum::Json(serde_json::json!({"cards":v})))
            .map_err(|_| denied());
    }
    let kind = match req.kind.as_deref() {
        Some("approval") => InteractionKind::Approval,
        Some("question") => InteractionKind::Question,
        _ => return Err(denied()),
    };
    let id = req.interaction_id.as_deref().ok_or_else(denied)?;
    match req.action.as_str() {
        "inspect" => authority
            .inspect(&node, &req.binding, kind, id)
            .await
            .map(|v| axum::Json(serde_json::json!({"card":v})))
            .map_err(|_| denied()),
        "status" => {
            let op = req.operation_id.as_deref().ok_or_else(denied)?;
            let status = authority
                .lookup_operation(&node, &req.binding, kind, id, op)
                .await
                .map_err(|_| denied())?;
            Ok(axum::Json(
                serde_json::json!({"status":bridge_status(status)}),
            ))
        }
        "answer" => {
            let transit = match req.transit_mode.as_deref() {
                None | Some("serverDurable") => HitlCapability::HitlServerDurableTransit,
                Some("ephemeral") => HitlCapability::HitlServerEphemeralTransit,
                _ => return Err(denied()),
            };
            let value = req.answer.ok_or_else(denied)?;
            if transit == HitlCapability::HitlServerEphemeralTransit
                && value.get("notes").is_some_and(|v| !v.is_null())
            {
                return Err(denied());
            }
            let answer = match kind {
                InteractionKind::Approval => {
                    OwnerAnswer::Approval(serde_json::from_value(value).map_err(|_| denied())?)
                }
                InteractionKind::Question => {
                    OwnerAnswer::Question(serde_json::from_value(value).map_err(|_| denied())?)
                }
            };
            let status = authority
                .answer(&node, &req.binding, id, answer, transit)
                .await?;
            Ok(axum::Json(
                serde_json::json!({"status":bridge_status(status)}),
            ))
        }
        _ => Err(denied()),
    }
}
fn bridge_status(status: OperationStatus) -> &'static str {
    match status {
        OperationStatus::Pending => "pending",
        OperationStatus::Applying => "applying",
        OperationStatus::Unconfirmed => "sentUnconfirmed",
        OperationStatus::Acknowledged => "acknowledged",
        OperationStatus::Withdrawn => "withdrawn",
        OperationStatus::Unknown => "unknown",
        OperationStatus::Rejected => "rejected",
    }
}

#[cfg(test)]
mod owner_projection_secrecy_tests {
    use super::*;
// Candidate for node_hitl_grants.rs tests. Uncompiled.
#[test]
fn owner_projection_normalizes_only_trusted_typed_secrecy() {
    let value = serde_json::json!({"type":"structuredQuestionnaire","intent":"question","questions":[
        {"id":"none","question":"One","options":[],"isMultiSelect":false},
        {"id":"false","question":"Two","options":[],"isMultiSelect":false,"isSecret":false},
        {"id":"true","question":"Three","options":[],"isMultiSelect":false,"isSecret":true}
    ]});
    let mut kind: pharos_api::ApprovalKind = serde_json::from_value(value.clone()).unwrap();
    let original = kind.clone();
    normalize_owner_approval(&mut kind);
    let projected = serde_json::to_value(&kind).unwrap();
    assert_eq!(projected["questions"][0]["isSecret"],false);
    assert_eq!(projected["questions"][1]["isSecret"],false);
    assert_eq!(projected["questions"][2]["isSecret"],true);
    assert!(serde_json::to_value(original).unwrap()["questions"][0].get("isSecret").is_none());
    let mut malformed = value; malformed["questions"][0]["isSecret"] = serde_json::json!("false");
    assert!(serde_json::from_value::<pharos_api::ApprovalKind>(malformed).is_err());
    let question = pharos_api::Question::new("q","Prompt");
    assert_eq!(serde_json::to_value(question).unwrap()["secret"],false);
    let mut secret_question = pharos_api::Question::new("q","Prompt"); secret_question.secret = true;
    assert_eq!(serde_json::to_value(secret_question).unwrap()["secret"],true);
    let mut tool: pharos_api::ApprovalKind = serde_json::from_value(serde_json::json!({"type":"toolPermission","toolName":"tool","params":{}})).unwrap();
    let before = serde_json::to_value(&tool).unwrap(); normalize_owner_approval(&mut tool);
    assert_eq!(serde_json::to_value(tool).unwrap(),before);
}

}
