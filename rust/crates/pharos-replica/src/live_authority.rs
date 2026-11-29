//! Current verified authority, independent from the endpoint's lifetime/key/address.
use std::collections::BTreeSet;
use std::sync::Arc;

use super::{ReplicaHandle, ReplicaHandleConfig};
use crate::{HostMachineService, PeerChatHandler, ReplicaRpcError};

/// Supplied by the owning configuration controller after signed Core admission.
/// Not a wire DTO; changing this state never changes the node or endpoint key.
pub struct ReplicaTrustState {
    pub trust_group_id: String,
    pub membership_epoch: u64,
    pub paired_endpoint_ids: Vec<String>,
    pub chat_handler: Option<Arc<dyn PeerChatHandler>>,
}

pub(super) struct LiveAuthority {
    pub trust_group_id: String,
    pub membership_epoch: u64,
    pub allowed: Option<Vec<String>>,
    pub chat: Option<Arc<dyn PeerChatHandler>>,
    pub machines: HostMachineService,
}
pub(super) struct AuthorityState {
    pub current: Arc<LiveAuthority>,
    pub enabled: bool,
}
impl AuthorityState {
    pub(super) fn new(config: &ReplicaHandleConfig) -> Result<Self, ReplicaRpcError> {
        Ok(Self {
            current: Arc::new(LiveAuthority::new(
                config,
                config.trust_group_id.clone(),
                config.membership_epoch,
                config.allowed_peer_endpoint_ids.clone(),
                config.host_chat_handler.clone(),
            )?),
            enabled: true,
        })
    }
}
impl LiveAuthority {
    fn new(
        config: &ReplicaHandleConfig,
        group: String,
        epoch: u64,
        allowed: Option<Vec<String>>,
        chat: Option<Arc<dyn PeerChatHandler>>,
    ) -> Result<Self, ReplicaRpcError> {
        if group.trim().is_empty()
            || group.len() > 512
            || group.chars().any(char::is_control)
            || epoch == 0
            || i64::try_from(epoch).is_err()
        {
            return Err(ReplicaRpcError::Invalid(
                "invalid current trust group or membership epoch".into(),
            ));
        }
        if let Some(ids) = &allowed {
            let mut seen = BTreeSet::new();
            for id in ids {
                let endpoint = id.parse::<crate::EndpointId>().map_err(|_| {
                    ReplicaRpcError::Invalid("invalid paired endpoint identity".into())
                })?;
                if endpoint.to_string() != *id || !seen.insert(endpoint) {
                    return Err(ReplicaRpcError::Invalid(
                        "duplicate or noncanonical paired endpoint identity".into(),
                    ));
                }
            }
        }
        let machines = HostMachineService::new(
            config.device_id.clone(),
            group.clone(),
            epoch,
            allowed.clone().unwrap_or_default(),
            config.host_machine_handler.clone(),
        );
        Ok(Self {
            trust_group_id: group,
            membership_epoch: epoch,
            allowed,
            chat,
            machines,
        })
    }
}
impl ReplicaHandle {
    pub(super) fn authority_snapshot(&self) -> Result<Arc<LiveAuthority>, ReplicaRpcError> {
        let current = self
            .authority
            .read()
            .map_err(|_| ReplicaRpcError::Runtime("node authority lock poisoned".into()))?;
        if !current.enabled {
            return Err(ReplicaRpcError::Unreachable(
                "node authority is being updated; no request submitted".into(),
            ));
        }
        Ok(current.current.clone())
    }

    /// Reject new application RPCs while the owning controller commits Core
    /// changes. Existing accepted requests may complete; none is replayed.
    /// The caller serializes its complete configuration operation.
    pub async fn suspend_authority(&self) -> Result<(), ReplicaRpcError> {
        let _writer = self.authority_writer.lock().await;
        self.authority
            .write()
            .map_err(|_| ReplicaRpcError::Runtime("node authority lock poisoned".into()))?
            .enabled = false;
        Ok(())
    }

    /// Install one verified policy and publish its application routes while new
    /// RPCs are disabled. A failed publisher leaves authority disabled, never
    /// restores an old grant. The callback is synchronous and must not send RPCs.
    pub async fn publish_verified_trust<F>(
        &self,
        state: ReplicaTrustState,
        publish: F,
    ) -> Result<(), ReplicaRpcError>
    where
        F: FnOnce() -> Result<(), ReplicaRpcError> + Send,
    {
        if self.node_store.is_some() && state.chat_handler.is_some() {
            return Err(ReplicaRpcError::Invalid(
                "chat is unavailable on node control".into(),
            ));
        }
        let candidate = LiveAuthority::new(
            &self.config,
            state.trust_group_id,
            state.membership_epoch,
            Some(state.paired_endpoint_ids),
            state.chat_handler,
        )?;
        let ids = candidate
            .allowed
            .as_ref()
            .unwrap()
            .iter()
            .map(|id| {
                id.parse::<crate::EndpointId>()
                    .map_err(|_| ReplicaRpcError::Invalid("invalid paired endpoint".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if ids.contains(&self.endpoint_id()) {
            return Err(ReplicaRpcError::Invalid(
                "local endpoint cannot be its own paired peer".into(),
            ));
        }
        let _writer = self.authority_writer.lock().await;
        {
            let group = if let Some(store) = &self.node_store {
                store
                    .lock()
                    .await
                    .get_trust_group(&candidate.trust_group_id)
            } else {
                self.store
                    .as_ref()
                    .expect("legacy store")
                    .lock()
                    .await
                    .get_trust_group(&candidate.trust_group_id)
            }
            .map_err(|e| ReplicaRpcError::Store(e.to_string()))?
            .ok_or_else(|| {
                ReplicaRpcError::Unauthorized("verified trust group is not persisted".into())
            })?;
            if group.membership_epoch != candidate.membership_epoch as i64 {
                return Err(ReplicaRpcError::Unauthorized(
                    "verified membership epoch differs from persistent authority".into(),
                ));
            }
        }
        {
            let mut current = self
                .authority
                .write()
                .map_err(|_| ReplicaRpcError::Runtime("node authority lock poisoned".into()))?;
            if current.current.trust_group_id == candidate.trust_group_id
                && current.current.membership_epoch > candidate.membership_epoch
            {
                return Err(ReplicaRpcError::Unauthorized(
                    "membership epoch cannot move backward".into(),
                ));
            }
            current.enabled = false;
        }
        if let Some(tcp) = &self.tcp {
            tcp.replace_allowed_peers(ids)
                .map_err(|e| ReplicaRpcError::Runtime(e.to_string()))?;
        }
        // Publication can fail after some application snapshots were replaced.
        // No new RPC may use those snapshots until the whole callback succeeds.
        publish()?;
        let mut current = self
            .authority
            .write()
            .map_err(|_| ReplicaRpcError::Runtime("node authority lock poisoned".into()))?;
        *current = AuthorityState {
            current: Arc::new(candidate),
            enabled: true,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ReplicaHandleConfig {
        ReplicaHandleConfig {
            data_dir: std::path::PathBuf::new(),
            device_id: "test-owner".into(),
            trust_group_id: "test-group".into(),
            membership_epoch: 1,
            runtime_socket: None,
            relay_disabled: true,
            tcp_bind: None,
            host_session_handler: None,
            host_machine_handler: None,
            host_chat_handler: None,
            allowed_peer_endpoint_ids: Some(vec![]),
        }
    }

    #[test]
    fn invalid_authority_is_rejected_before_binding_or_persistence() {
        for group in ["", "  ", "bad\ngroup"] {
            let mut config = config();
            config.trust_group_id = group.into();
            assert!(AuthorityState::new(&config).is_err());
        }
        for epoch in [0, u64::MAX] {
            let mut config = config();
            config.membership_epoch = epoch;
            assert!(AuthorityState::new(&config).is_err());
        }
        let mut config = config();
        config.trust_group_id = "x".repeat(513);
        assert!(AuthorityState::new(&config).is_err());
    }

    #[test]
    fn endpoint_lists_require_unique_canonical_keys() {
        let id = pharos_iroh::SecretKey::generate().public().to_string();
        let mut config = config();
        config.allowed_peer_endpoint_ids = Some(vec![id.clone()]);
        assert!(AuthorityState::new(&config).is_ok());
        for ids in [
            vec![id.clone(), id.clone()],
            vec!["invalid".into()],
            vec![format!(" {id}")],
        ] {
            config.allowed_peer_endpoint_ids = Some(ids);
            assert!(AuthorityState::new(&config).is_err());
        }
    }

    #[test]
    fn explicit_empty_policy_stays_distinct_from_legacy_unrestricted_policy() {
        let mut config = config();
        let empty = AuthorityState::new(&config).unwrap();
        assert_eq!(empty.current.allowed, Some(vec![]));
        assert!(empty.enabled);
        config.allowed_peer_endpoint_ids = None;
        let legacy = AuthorityState::new(&config).unwrap();
        assert_eq!(legacy.current.allowed, None);
        assert_eq!(legacy.current.trust_group_id, "test-group");
        assert_eq!(legacy.current.membership_epoch, 1);
    }
}
