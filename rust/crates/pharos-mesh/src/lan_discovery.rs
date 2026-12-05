//! LAN address observations, never pairing or transport authority. One owned
//! mDNS daemon publishes the current TCP listener and serializes bounded scans.
use mdns_sd::{DaemonEvent, IfKind, ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use thiserror::Error;
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};

pub const LAN_SERVICE_TYPE: &str = "_pharos._tcp.local.";
pub const NODE_READ_SERVICE_TYPE: &str = "_pharos-node._tcp.local.";
const LEGACY_WIRE: &str = "phm1-tls";
const NODE_READ_WIRE: &str = "pharos-node-read/1";
#[derive(Debug, Error)]
pub enum LanDiscoveryError {
    #[error("invalid Bonjour identity, listener or observation window")]
    Invalid,
    #[error("Bonjour setup unavailable")]
    Setup,
    #[error("Bonjour observation already in progress")]
    Busy,
    #[error("Bonjour daemon is closed or observation stream ended")]
    Closed,
    #[error("Bonjour network error; discovery is not a complete observation")]
    Network,
    #[error("Bonjour observation exceeded its bounded result limit")]
    Limit,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanAdvertisement {
    pub machine_id: String,
    pub endpoint_id: String,
    pub instance_id: String,
    pub service_name: String,
    pub hostname: String,
    pub tcp_listener: SocketAddr,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanDiscoveryStatus {
    pub advertisement: Option<LanAdvertisement>,
    pub announcement_observed: bool,
    pub observing: bool,
    pub closed: bool,
    pub error: Option<&'static str>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanCandidate {
    pub machine_id: String,
    pub endpoint_id: String,
    pub instance_id: String,
    pub service_name: String,
    pub hostname: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub observed_at: String,
    pub identity_conflict: bool,
    pub authenticated: bool,
    pub reachability: &'static str,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanObservation {
    pub source: &'static str,
    pub sampled_at: String,
    pub window_ms: u64,
    pub window_complete: bool,
    pub candidates: Vec<LanCandidate>,
}
fn timestamp() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "unknown".into())
}
fn valid_machine(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.trim() == value
        && !value.chars().any(char::is_control)
}
fn advertisement_for(
    service_type: &str,
    wire: &str,
    machine: &str,
    endpoint: &str,
    listener: SocketAddr,
    instance: uuid::Uuid,
) -> Result<(LanAdvertisement, ServiceInfo), LanDiscoveryError> {
    let endpoint: crate::EndpointId = endpoint.parse().map_err(|_| LanDiscoveryError::Invalid)?;
    if !valid_machine(machine)
        || listener.port() == 0
        || listener.ip().is_loopback()
        || listener.ip().is_multicast()
    {
        return Err(LanDiscoveryError::Invalid);
    }
    let name = format!("pharos-{}", instance.simple());
    let hostname = format!("{name}.local.");
    let properties = [
        ("machine", machine.to_owned()),
        ("endpoint", endpoint.to_string()),
        ("instance", instance.to_string()),
        ("wire", wire.into()),
        ("version", "1".into()),
        ("af", if listener.is_ipv4() { "4" } else { "6" }.into()),
    ];
    let ip = if listener.ip().is_unspecified() {
        String::new()
    } else {
        listener.ip().to_string()
    };
    let mut info = ServiceInfo::new(
        service_type,
        &name,
        &hostname,
        ip,
        listener.port(),
        &properties[..],
    )
    .map_err(|_| LanDiscoveryError::Invalid)?;
    if listener.ip().is_unspecified() {
        info = info.enable_addr_auto();
        info.set_interfaces(vec![if listener.is_ipv4() {
            IfKind::IPv4
        } else {
            IfKind::IPv6
        }]);
    } else {
        info.set_interfaces(vec![IfKind::Addr(listener.ip())]);
    }
    let ad = LanAdvertisement {
        machine_id: machine.into(),
        endpoint_id: endpoint.to_string(),
        instance_id: instance.to_string(),
        service_name: info.get_fullname().into(),
        hostname,
        tcp_listener: listener,
    };
    Ok((ad, info))
}
#[cfg(test)]
fn candidate_for(info: &ResolvedService, service_type: &str, wire: &str) -> Option<LanCandidate> {
    candidate_with_reason(info, service_type, wire).ok()
}

fn candidate_with_reason(
    info: &ResolvedService,
    service_type: &str,
    wire: &str,
) -> Result<LanCandidate, &'static str> {
    if !info.ty_domain.eq_ignore_ascii_case(service_type) {
        return Err("type");
    }
    if info.get_port() == 0 {
        return Err("port");
    }
    if info.get_property_val_str("wire") != Some(wire) {
        return Err("wire");
    }
    if info.get_property_val_str("version") != Some("1") {
        return Err("version");
    }
    let machine = info.get_property_val_str("machine").ok_or("machine")?;
    if !valid_machine(machine) {
        return Err("machine");
    }
    let endpoint: crate::EndpointId = info
        .get_property_val_str("endpoint")
        .ok_or("endpoint")?
        .parse()
        .map_err(|_| "endpoint")?;
    let instance = uuid::Uuid::parse_str(info.get_property_val_str("instance").ok_or("instance")?)
        .map_err(|_| "instance")?;
    let family = info.get_property_val_str("af").ok_or("af")?;
    if !matches!(family, "4" | "6") {
        return Err("af");
    }
    let hostname = info.get_hostname();
    if hostname.len() > 253 || !hostname.to_ascii_lowercase().ends_with(".local.") {
        return Err("hostname");
    }
    let mut addresses = BTreeSet::new();
    let mut total = 0usize;
    let mut ipv4 = 0usize;
    let mut ipv6 = 0usize;
    let mut loopback = 0usize;
    let mut unspecified = 0usize;
    let mut multicast = 0usize;
    let mut family_match = 0usize;
    for address in info.get_addresses() {
        let ip = address.to_ip_addr();
        total += 1;
        ipv4 += usize::from(ip.is_ipv4());
        ipv6 += usize::from(ip.is_ipv6());
        loopback += usize::from(ip.is_loopback());
        unspecified += usize::from(ip.is_unspecified());
        multicast += usize::from(ip.is_multicast());
        family_match += usize::from(ip.is_ipv4() == (family == "4"));
        if !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && (ip.is_ipv4() == (family == "4"))
        {
            // Preserve the interface scope in link-local IPv6 addresses.
            addresses.insert(address.to_string());
        }
    }
    if addresses.is_empty() || addresses.len() > 32 {
        tracing::debug!(target: "pharos_lan_probe", total, ipv4, ipv6, loopback,
            unspecified, multicast, family_match, accepted_unique = addresses.len(),
            "candidate_address_counts");
        return Err("address");
    }
    Ok(LanCandidate {
        machine_id: machine.into(),
        endpoint_id: endpoint.to_string(),
        instance_id: instance.to_string(),
        service_name: info.get_fullname().into(),
        hostname: hostname.into(),
        addresses: addresses.into_iter().collect(),
        port: info.get_port(),
        observed_at: timestamp(),
        identity_conflict: false,
        authenticated: false,
        reachability: "unverified",
    })
}
fn mark_conflicts(rows: &mut [LanCandidate]) {
    let mut claims: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    for row in rows.iter() {
        claims
            .entry(row.machine_id.clone())
            .or_default()
            .insert((row.endpoint_id.clone(), row.instance_id.clone()));
    }
    for row in rows {
        row.identity_conflict = claims[&row.machine_id].len() > 1;
    }
}
struct BrowseLease<'a> {
    daemon: &'a ServiceDaemon,
    observing: &'a AtomicBool,
    service_type: &'static str,
}
impl Drop for BrowseLease<'_> {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(self.service_type);
        self.observing.store(false, Ordering::Release);
    }
}

pub struct LanDiscovery {
    daemon: ServiceDaemon,
    status: Arc<Mutex<LanDiscoveryStatus>>,
    monitor: JoinHandle<()>,
    browse: AsyncMutex<()>,
    closing: AtomicBool,
    observing: AtomicBool,
    instance: uuid::Uuid,
    service_type: &'static str,
    wire: &'static str,
}
impl LanDiscovery {
    pub fn new() -> Result<Self, LanDiscoveryError> {
        Self::with_profile(LAN_SERVICE_TYPE, LEGACY_WIRE)
    }
    pub fn new_node_read() -> Result<Self, LanDiscoveryError> {
        Self::with_profile(NODE_READ_SERVICE_TYPE, NODE_READ_WIRE)
    }
    fn with_profile(
        service_type: &'static str,
        wire: &'static str,
    ) -> Result<Self, LanDiscoveryError> {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| LanDiscoveryError::Setup)?;
        let daemon = ServiceDaemon::new().map_err(|_| LanDiscoveryError::Setup)?;
        // LAN candidates exclude loopback, so do not advertise or browse on it.
        if daemon.disable_interface(vec![IfKind::LoopbackV4, IfKind::LoopbackV6]).is_err() {
            let _ = daemon.shutdown();
            return Err(LanDiscoveryError::Setup);
        }
        let receiver = match daemon.monitor() {
            Ok(r) => r,
            Err(_) => {
                let _ = daemon.shutdown();
                return Err(LanDiscoveryError::Setup);
            }
        };
        let status = Arc::new(Mutex::new(LanDiscoveryStatus::default()));
        let monitor_status = status.clone();
        let monitor = runtime.spawn(async move {
            while let Ok(event) = receiver.recv_async().await {
                if let Ok(mut status) = monitor_status.lock() {
                    match event {
                        DaemonEvent::Announce(_, _) => status.announcement_observed = true,
                        DaemonEvent::Error(_) => status.error = Some("bonjourNetworkError"),
                        DaemonEvent::NameChange(_) => status.error = Some("bonjourNameConflict"),
                        _ => {}
                    }
                }
            }
        });
        Ok(Self {
            daemon,
            status,
            monitor,
            browse: AsyncMutex::new(()),
            closing: AtomicBool::new(false),
            observing: AtomicBool::new(false),
            instance: uuid::Uuid::new_v4(),
            service_type,
            wire,
        })
    }
    pub fn status(&self) -> LanDiscoveryStatus {
        let mut status = self
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(LanDiscoveryStatus {
                error: Some("bonjourStateUnavailable"),
                ..Default::default()
            });
        status.observing = self.observing.load(Ordering::Acquire);
        status
    }
    pub fn advertise(
        &self,
        machine: &str,
        endpoint: &str,
        listener: SocketAddr,
    ) -> Result<(), LanDiscoveryError> {
        if self.closing.load(Ordering::Acquire) {
            return Err(LanDiscoveryError::Closed);
        }
        let (ad, info) = advertisement_for(
            self.service_type,
            self.wire,
            machine,
            endpoint,
            listener,
            self.instance,
        )?;
        let mut status = self.status.lock().map_err(|_| LanDiscoveryError::Setup)?;
        if let Some(old) = &status.advertisement {
            if old.machine_id == ad.machine_id
                && old.endpoint_id == ad.endpoint_id
                && old.tcp_listener == listener
            {
                return Ok(());
            }
            return Err(LanDiscoveryError::Invalid);
        }
        self.daemon
            .register(info)
            .map_err(|_| LanDiscoveryError::Network)?;
        status.advertisement = Some(ad);
        Ok(())
    }
    pub async fn observe(&self, window_ms: u64) -> Result<LanObservation, LanDiscoveryError> {
        if !(250..=10_000).contains(&window_ms) {
            return Err(LanDiscoveryError::Invalid);
        }
        let _gate = self
            .browse
            .try_lock()
            .map_err(|_| LanDiscoveryError::Busy)?;
        if self.closing.load(Ordering::Acquire) {
            return Err(LanDiscoveryError::Closed);
        }
        let receiver = self
            .daemon
            .browse(self.service_type)
            .map_err(|_| LanDiscoveryError::Network)?;
        tracing::debug!(target: "pharos_lan_probe", "browse_started");
        self.observing.store(true, Ordering::Release);
        let _lease = BrowseLease {
            daemon: &self.daemon,
            observing: &self.observing,
            service_type: self.service_type,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_millis(window_ms);
        let mut seen = BTreeMap::new();
        loop {
            match tokio::time::timeout_at(deadline, receiver.recv_async()).await {
                Err(_) => break,
                Ok(Err(_)) => return Err(LanDiscoveryError::Closed),
                Ok(Ok(ServiceEvent::ServiceFound(_, _))) => {
                    tracing::debug!(target: "pharos_lan_probe", "service_found");
                }
                Ok(Ok(ServiceEvent::ServiceResolved(service))) => {
                    tracing::debug!(target: "pharos_lan_probe", "service_resolved");
                    match candidate_with_reason(&service, self.service_type, self.wire) {
                        Ok(row) => {
                            tracing::debug!(target: "pharos_lan_probe", "candidate_accepted");
                            seen.insert(row.service_name.clone(), row);
                            if seen.len() > 128 {
                                return Err(LanDiscoveryError::Limit);
                            }
                        }
                        Err(reason) => {
                            tracing::debug!(target: "pharos_lan_probe", reason, "candidate_rejected")
                        }
                    }
                }
                Ok(Ok(ServiceEvent::ServiceRemoved(_, name))) => {
                    seen.remove(&name);
                }
                Ok(Ok(ServiceEvent::SearchStopped(_))) => return Err(LanDiscoveryError::Closed),
                _ => {}
            }
        }
        if self.closing.load(Ordering::Acquire) {
            return Err(LanDiscoveryError::Closed);
        }
        if self.status().error.is_some() {
            return Err(LanDiscoveryError::Network);
        }
        let mut candidates: Vec<_> = seen.into_values().collect();
        tracing::debug!(target: "pharos_lan_probe", candidate_count = candidates.len(), "browse_finished");
        mark_conflicts(&mut candidates);
        Ok(LanObservation {
            source: "bonjour",
            sampled_at: timestamp(),
            window_ms,
            window_complete: true,
            candidates,
        })
    }
    pub async fn shutdown(&self) -> Result<(), LanDiscoveryError> {
        if self.closing.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Some(ad) = self.status().advertisement
            && let Ok(receipt) = self.daemon.unregister(&ad.service_name)
        {
            let _ = tokio::time::timeout(Duration::from_secs(1), receipt.recv_async()).await;
        }
        let outcome = match self.daemon.shutdown() {
            Ok(receipt) => {
                match tokio::time::timeout(Duration::from_secs(2), receipt.recv_async()).await {
                    Ok(Ok(mdns_sd::DaemonStatus::Shutdown)) => Ok(()),
                    _ => Err(LanDiscoveryError::Network),
                }
            }
            Err(_) => Err(LanDiscoveryError::Network),
        };
        self.monitor.abort();
        if let Ok(mut status) = self.status.lock() {
            status.closed = outcome.is_ok();
            if outcome.is_err() {
                status.error = Some("bonjourShutdownUnverified");
            }
        }
        outcome
    }
}
impl Drop for LanDiscovery {
    fn drop(&mut self) {
        self.monitor.abort();
        self.closing.store(true, Ordering::Release);
        let status = self.status();
        if !status.closed {
            if let Some(ad) = status.advertisement {
                let _ = self.daemon.unregister(&ad.service_name);
            }
            let _ = self.daemon.shutdown();
        }
    }
}

#[cfg(test)]
fn advertisement(
    machine: &str,
    endpoint: &str,
    listener: SocketAddr,
    instance: uuid::Uuid,
) -> Result<(LanAdvertisement, ServiceInfo), LanDiscoveryError> {
    advertisement_for(
        LAN_SERVICE_TYPE,
        LEGACY_WIRE,
        machine,
        endpoint,
        listener,
        instance,
    )
}
#[cfg(test)]
fn candidate(info: &ResolvedService) -> Option<LanCandidate> {
    candidate_for(info, LAN_SERVICE_TYPE, LEGACY_WIRE)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(machine: &str, endpoint: &str, instance: uuid::Uuid) -> ResolvedService {
        advertisement(
            machine,
            endpoint,
            "192.0.2.10:43127".parse().unwrap(),
            instance,
        )
        .unwrap()
        .1
        .as_resolved_service()
    }
    #[test]
    fn node_read_discovery_is_isolated_from_legacy() {
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        let (_, info) = advertisement_for(
            NODE_READ_SERVICE_TYPE,
            NODE_READ_WIRE,
            "local",
            &endpoint,
            "192.0.2.10:43127".parse().unwrap(),
            uuid::Uuid::new_v4(),
        )
        .unwrap();
        let resolved = info.as_resolved_service();
        assert!(candidate_for(&resolved, NODE_READ_SERVICE_TYPE, NODE_READ_WIRE).is_some());
        assert!(candidate_for(&resolved, LAN_SERVICE_TYPE, LEGACY_WIRE).is_none());
        let legacy = sample("local", &endpoint, uuid::Uuid::new_v4());
        assert!(candidate_for(&legacy, NODE_READ_SERVICE_TYPE, NODE_READ_WIRE).is_none());
    }
    #[test]
    fn advertisement_and_observation_keep_identity_but_never_grant_authentication() {
        let endpoint = pharos_iroh::SecretKey::generate().public();
        let info = sample("stable-owner", &endpoint.to_string(), uuid::Uuid::new_v4());
        let c = candidate(&info).unwrap();
        assert_eq!(c.machine_id, "stable-owner");
        assert_eq!(c.endpoint_id, endpoint.to_string());
        assert_eq!(c.addresses, ["192.0.2.10"]);
        assert!(!c.authenticated);
        assert_eq!(c.reachability, "unverified");
    }
    #[test]
    fn malformed_or_unusable_advertisements_are_not_route_candidates() {
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        for (machine, ep, listener) in [
            ("", endpoint.as_str(), "0.0.0.0:1"),
            ("owner", "not-a-key", "0.0.0.0:1"),
            ("owner", endpoint.as_str(), "127.0.0.1:12"),
            ("owner", endpoint.as_str(), "0.0.0.0:0"),
        ] {
            assert!(
                advertisement(machine, ep, listener.parse().unwrap(), uuid::Uuid::new_v4())
                    .is_err()
            );
        }
        let mut info = sample("owner", &endpoint, uuid::Uuid::new_v4());
        info.port = 0;
        assert_eq!(
            candidate_with_reason(&info, LAN_SERVICE_TYPE, LEGACY_WIRE).unwrap_err(),
            "port"
        );
        assert!(candidate(&info).is_none());
        info = sample("owner", &endpoint, uuid::Uuid::new_v4());
        info.ty_domain = "_other._tcp.local.".into();
        assert_eq!(
            candidate_with_reason(&info, LAN_SERVICE_TYPE, LEGACY_WIRE).unwrap_err(),
            "type"
        );
        assert!(candidate(&info).is_none());
        let mut info = sample("owner", &endpoint, uuid::Uuid::new_v4());
        info.host = "invalid.example.".into();
        assert_eq!(
            candidate_with_reason(&info, LAN_SERVICE_TYPE, LEGACY_WIRE).unwrap_err(),
            "hostname"
        );
        info = sample("owner", &endpoint, uuid::Uuid::new_v4());
        info.addresses.clear();
        assert_eq!(
            candidate_with_reason(&info, LAN_SERVICE_TYPE, LEGACY_WIRE).unwrap_err(),
            "address"
        );
    }
    #[test]
    fn address_filter_keeps_matching_unicast_only() {
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        let mut info = sample("owner", &endpoint, uuid::Uuid::new_v4());
        info.addresses.clear();
        for value in ["127.0.0.1", "0.0.0.0", "224.0.0.1", "2001:db8::1"] {
            let ip: std::net::IpAddr = value.parse().unwrap();
            info.addresses.insert(ip.into());
        }
        assert_eq!(candidate_with_reason(&info, LAN_SERVICE_TYPE, LEGACY_WIRE).unwrap_err(), "address");
        info.addresses.insert("192.0.2.10".parse::<std::net::IpAddr>().unwrap().into());
        assert_eq!(candidate(&info).unwrap().addresses, ["192.0.2.10"]);
    }
    #[test]
    fn duplicated_device_claims_are_observable_not_merged_into_a_trusted_owner() {
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        let mut rows = vec![
            candidate(&sample("same-owner", &endpoint, uuid::Uuid::new_v4())).unwrap(),
            candidate(&sample("same-owner", &endpoint, uuid::Uuid::new_v4())).unwrap(),
        ];
        mark_conflicts(&mut rows);
        assert!(rows.iter().all(|r| r.identity_conflict && !r.authenticated));
        rows.pop();
        mark_conflicts(&mut rows);
        assert!(!rows[0].identity_conflict);
    }
    #[test]
    fn untrusted_txt_cannot_smuggle_roles_or_tokens_into_discovery_output() {
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        let instance = uuid::Uuid::new_v4().to_string();
        let mut properties = BTreeMap::from([
            ("machine", "claimed-owner".to_owned()),
            ("endpoint", endpoint),
            ("instance", instance),
            ("wire", "phm1-tls".into()),
            ("version", "1".into()),
            ("af", "4".into()),
            ("roles", "controller".into()),
            ("token", "MUST_NOT_PROJECT_TXT_TOKEN".into()),
        ]);
        let make = |properties: &BTreeMap<&str, String>| {
            ServiceInfo::new(
                LAN_SERVICE_TYPE,
                "owned-txt",
                "owned-txt.local.",
                "192.0.2.20",
                43127,
                &properties
                    .iter()
                    .map(|(k, v)| (*k, v.as_str()))
                    .collect::<Vec<_>>()[..],
            )
            .unwrap()
            .as_resolved_service()
        };
        let observed = candidate(&make(&properties)).unwrap();
        let output = serde_json::to_string(&observed).unwrap();
        assert!(!output.contains("MUST_NOT_PROJECT_TXT_TOKEN"));
        assert!(!output.contains("controller"));
        assert!(!observed.authenticated);
        properties.insert("endpoint", "invalid-key".into());
        assert!(candidate(&make(&properties)).is_none());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "native multicast/Bonjour context required; run explicitly, never count as offline proof"]
    async fn native_standard_port_browse_cancel_and_shutdown() {
        let publisher = LanDiscovery::new().unwrap();
        let browser = Arc::new(LanDiscovery::new().unwrap());
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let endpoint = pharos_iroh::SecretKey::generate().public().to_string();
        let machine = format!("owned-native-{}", uuid::Uuid::new_v4());
        publisher
            .advertise(&machine, &endpoint, listener.local_addr().unwrap())
            .unwrap();
        let seen = browser.observe(5000).await.unwrap();
        let own = seen
            .candidates
            .iter()
            .find(|c| c.machine_id == machine)
            .expect("actual standard-port multicast service not discovered");
        assert_eq!(own.endpoint_id, endpoint);
        assert_eq!(own.port, listener.local_addr().unwrap().port());
        assert!(!own.authenticated);
        let running = tokio::spawn({
            let browser = browser.clone();
            async move { browser.observe(10_000).await }
        });
        let wait = tokio::time::timeout(Duration::from_secs(2), async {
            while !browser.status().observing {
                tokio::task::yield_now().await;
            }
        })
        .await;
        if wait.is_err() {
            if running.is_finished() {
                panic!("scan ended before observed active: {:?}", running.await);
            }
            panic!("scan still running but active observation never appeared");
        }
        assert!(matches!(
            browser.observe(250).await,
            Err(LanDiscoveryError::Busy)
        ));
        running.abort();
        assert!(running.await.unwrap_err().is_cancelled());
        assert!(!browser.status().observing);
        let after_cancel = browser.observe(250).await.unwrap();
        assert!(after_cancel.window_complete);
        publisher.shutdown().await.unwrap();
        assert!(publisher.status().closed);
        browser.shutdown().await.unwrap();
        if let Some(export) = std::env::var_os("PHAROS_PAIRING_EVIDENCE_DIR") {
            let export = std::path::PathBuf::from(export);
            std::fs::create_dir_all(&export).unwrap();
            let file = export.join("bonjour-core-proof.json");
            let body=serde_json::to_vec_pretty(&serde_json::json!({"machine":machine,"endpoint":endpoint,"firstObservation":seen,"afterCancelledScan":after_cancel,"busyRejected":true,"cancelledWaiterReleasedBrowseLease":true,"publisherClosed":publisher.status(),"browserClosed":browser.status(),"physicalMachines":1,"provider":"none"})).unwrap();
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(file).unwrap().write_all(&body).unwrap();
        }
        assert!(matches!(
            browser.observe(250).await,
            Err(LanDiscoveryError::Closed)
        ));
    }
}
