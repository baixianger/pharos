//! Fresh Server authorization for the dedicated read-only Node LAN transport.
//! No authorization result is persisted or sufficient for a later request.
use crate::node_directory_mapping::{VerifiedEnrollment, load_enrollment};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct LanIdentity {
    pub device_path: PathBuf,
    pub data_dir: PathBuf,
    pub local_node_id: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerProof {
    pub server_origin: String,
    pub node_id: String,
    pub local_node_id: String,
    pub owner_principal_id: String,
    pub peer_node_id: String,
    pub peer_local_node_id: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerList {
    pub server_origin: String,
    pub node_id: String,
    pub local_node_id: String,
    pub owner_principal_id: String,
    pub peers: Vec<PeerRow>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerRow {
    pub peer_node_id: String,
    pub peer_local_node_id: String,
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id != "."
        && id != ".."
        && !id
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}
impl LanIdentity {
    pub fn snapshot(&self) -> Result<VerifiedEnrollment, &'static str> {
        let key_path = self.data_dir.join("signing.key");
        let bytes = crate::node_hitl_grants::read_private_bytes(&key_path)?;
        let key = pharos_mesh::load_signing_key(&self.data_dir)
            .map_err(|_| "LAN identity unavailable")?;
        if crate::node_hitl_grants::read_private_bytes(&key_path)? != bytes {
            return Err("LAN identity changed");
        }
        let mut node_id = String::from("ed25519:");
        use std::fmt::Write as _;
        for byte in key.verifying_key().as_bytes() {
            write!(&mut node_id, "{byte:02x}").map_err(|_| "LAN identity unavailable")?;
        }
        let mut binding = load_enrollment(self.device_path.clone(), &self.local_node_id, &node_id)?;
        binding.signing_snapshot = Some((key_path, bytes));
        Ok(binding)
    }
    pub fn unchanged(&self, binding: &VerifiedEnrollment) -> bool {
        crate::node_hitl_grants::read_private_bytes(&binding.device_path)
            .ok()
            .as_deref()
            == Some(binding.device_snapshot.as_slice())
            && binding
                .signing_snapshot
                .as_ref()
                .is_some_and(|(path, bytes)| {
                    crate::node_hitl_grants::read_private_bytes(path)
                        .ok()
                        .as_deref()
                        == Some(bytes.as_slice())
                })
    }
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        b: &VerifiedEnrollment,
        peer: Option<&str>,
    ) -> Result<T, &'static str> {
        if !valid_id(&b.tenant_id) || peer.is_some_and(|id| !valid_id(id)) {
            return Err("invalid peer");
        }
        let mut url = b.base.clone();
        {
            let mut path = url.path_segments_mut().map_err(|_| "invalid server")?;
            path.pop_if_empty().extend([
                "api",
                "v1",
                "tenants",
                &b.tenant_id,
                "nodes",
                "me",
                "peers",
            ]);
            if let Some(id) = peer {
                path.push(id);
            }
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "authorization unavailable")?;
        let mut response = client
            .get(url)
            .bearer_auth(&b.credential)
            .header("Origin", &b.server_origin)
            .send()
            .await
            .map_err(|_| "authorization unavailable")?;
        if !response.status().is_success() {
            return Err("authorization denied or unavailable");
        }
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "authorization unavailable")?
        {
            if data.len().saturating_add(chunk.len()) > 131_072 {
                return Err("authorization response too large");
            }
            data.extend_from_slice(&chunk);
        }
        let result = serde_json::from_slice(&data).map_err(|_| "invalid authorization response")?;
        if !self.unchanged(b) {
            return Err("LAN identity changed");
        }
        Ok(result)
    }
    pub async fn lookup(
        &self,
        b: &VerifiedEnrollment,
        peer: &str,
    ) -> Result<PeerProof, &'static str> {
        let proof: PeerProof = self.get(b, Some(peer)).await?;
        if proof.server_origin != b.server_origin
            || proof.node_id != b.node_id
            || proof.local_node_id != b.local_node_id
            || proof.peer_node_id != peer
            || !valid_id(&proof.owner_principal_id)
            || !valid_id(&proof.peer_local_node_id)
            || proof.peer_node_id == b.node_id
        {
            return Err("invalid authorization response");
        }
        Ok(proof)
    }
    pub async fn peers(&self, b: &VerifiedEnrollment) -> Result<PeerList, &'static str> {
        let list: PeerList = self.get(b, None).await?;
        let mut node_ids = std::collections::HashSet::new();
        let mut local_ids = std::collections::HashSet::new();
        if list.peers.iter().any(|peer| {
            !node_ids.insert(&peer.peer_node_id) || !local_ids.insert(&peer.peer_local_node_id)
        }) {
            return Err("invalid authorization response");
        }
        if list.server_origin != b.server_origin
            || list.node_id != b.node_id
            || list.local_node_id != b.local_node_id
            || !valid_id(&list.owner_principal_id)
            || list.peers.len() > 256
            || list.peers.iter().any(|p| {
                !valid_id(&p.peer_node_id)
                    || !valid_id(&p.peer_local_node_id)
                    || p.peer_node_id == b.node_id
            })
        {
            return Err("invalid authorization response");
        }
        Ok(list)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn lookup_verifies_response_and_binding_after_network() {
        use std::{
            io::{Read, Write},
            os::unix::fs::PermissionsExt,
        };
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("device");
        let key = dir.path().join("key");
        std::fs::write(&device, b"device").unwrap();
        std::fs::write(&key, b"key").unwrap();
        for path in [&device, &key] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let origin = format!("http://{address}");
        let server_origin = origin.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let n = stream.read(&mut request).unwrap();
            assert!(
                std::str::from_utf8(&request[..n])
                    .unwrap()
                    .starts_with("GET /api/v1/tenants/t/nodes/me/peers/peer ")
            );
            let body=serde_json::json!({"serverOrigin":server_origin,"nodeId":"self","localNodeId":"local","ownerPrincipalId":"person","peerNodeId":"peer","peerLocalNodeId":"remote"}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let base = reqwest::Url::parse(&format!("{origin}/")).unwrap();
        let identity = LanIdentity {
            device_path: device.clone(),
            data_dir: dir.path().into(),
            local_node_id: "local".into(),
        };
        let binding = VerifiedEnrollment {
            device_path: device,
            device_snapshot: b"device".to_vec(),
            server_origin: origin,
            base,
            tenant_id: "t".into(),
            node_id: "self".into(),
            local_node_id: "local".into(),
            credential: "synthetic".into(),
            signing_snapshot: Some((key, b"key".to_vec())),
        };
        let proof = identity.lookup(&binding, "peer").await.unwrap();
        server.join().unwrap();
        assert_eq!(proof.peer_local_node_id, "remote");
        std::fs::write(&binding.device_path, b"changed").unwrap();
        assert!(!identity.unchanged(&binding));
    }
    #[test]
    fn rejects_path_escape() {
        for v in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(!valid_id(v));
        }
        assert!(valid_id("ed25519:abcdef"));
    }
}
