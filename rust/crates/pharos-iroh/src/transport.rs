//! Iroh endpoint wrapper that exchanges one PHM1 request/response per bi-stream.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, RelayMode, presets};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use thiserror::Error;
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::frame::{FrameError, MeshStreamFrame, MeshStreamFrameKind, read_frame, write_frame};

/// Pharos mesh ALPN (Swift `DistributedMeshProtocol.alpn`).
pub const PHAROS_MESH_ALPN: &[u8] = b"me.pai.pharos/mesh/1";

#[derive(Debug, Error)]
pub enum MeshIrohError {
    #[error("iroh: {0}")]
    Iroh(String),
    #[error("frame: {0}")]
    Frame(#[from] FrameError),
    #[error("timeout waiting for peer response")]
    Timeout,
    #[error("no mesh request handler installed")]
    NoHandler,
    #[error("invalid endpoint id: {0}")]
    InvalidEndpointId(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type MeshRequestHandler =
    Arc<dyn Fn(MeshTransportExchange, EndpointId) -> BoxFut<MeshTransportExchange> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshTransportExchange {
    pub header: Vec<u8>,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct PeerDial {
    pub endpoint_id: EndpointId,
    pub addr: Option<EndpointAddr>,
    /// Explicit TCP route; None selects Iroh. Never replay via another route.
    pub tcp_address: Option<crate::TcpPeerAddress>,
}

impl PeerDial {
    /// Resolve optional routing hints for this exact authenticated endpoint.
    pub fn validated_addr(&self) -> Result<EndpointAddr, MeshIrohError> {
        let addr = self
            .addr
            .clone()
            .unwrap_or_else(|| EndpointAddr::new(self.endpoint_id));
        if addr.id != self.endpoint_id {
            return Err(MeshIrohError::InvalidEndpointId(
                "routing hint does not match selected peer".into(),
            ));
        }
        Ok(addr)
    }
}

/// Long-lived Iroh endpoint + router for Pharos mesh ALPN.
pub struct MeshIrohEndpoint {
    endpoint: Endpoint,
    router: Router,
    secret_key: SecretKey,
    handler: Arc<Mutex<Option<MeshRequestHandler>>>,
    lease: std::sync::Mutex<Option<EndpointLease>>,
}

#[derive(Clone)]
struct MeshProtocol {
    handler: Arc<Mutex<Option<MeshRequestHandler>>>,
}

impl std::fmt::Debug for MeshProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshProtocol").finish_non_exhaustive()
    }
}

impl ProtocolHandler for MeshProtocol {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let remote = connection.remote_id();
        loop {
            let (mut send, mut recv) = match connection.accept_bi().await {
                Ok(stream) => stream,
                Err(err) => {
                    debug!(%remote, error = %err, "mesh accept_bi ended");
                    break;
                }
            };
            let request = match read_frame(&mut recv).await {
                Ok(frame) => frame,
                Err(err) => {
                    warn!(%remote, error = %err, "failed to read mesh request frame");
                    break;
                }
            };
            if request.kind != MeshStreamFrameKind::Request {
                warn!(%remote, "peer sent non-request frame on accept path");
                break;
            }
            let exchange = MeshTransportExchange {
                header: request.header,
                body: request.body,
            };
            let response = {
                let guard = self.handler.lock().await;
                let Some(handler) = guard.as_ref() else {
                    warn!(%remote, "no mesh request handler installed");
                    break;
                };
                let fut = handler(exchange, remote);
                drop(guard);
                fut.await
            };
            let frame = MeshStreamFrame {
                kind: MeshStreamFrameKind::Response,
                header: response.header,
                body: response.body,
            };
            if let Err(err) = write_frame(&mut send, &frame).await {
                warn!(%remote, error = %err, "failed to write mesh response frame");
                break;
            }
            let _ = send.finish();
        }
        Ok(())
    }
}

impl MeshIrohEndpoint {
    /// Bind a new endpoint. When `data_dir` is set, persist/restore the secret key
    /// under `{data_dir}/iroh-secret.key` (32 bytes).
    pub async fn bind(
        data_dir: Option<&Path>,
        relay_disabled: bool,
    ) -> Result<Self, MeshIrohError> {
        let lease = acquire_endpoint_lease(data_dir)?;
        let secret_key = load_or_create_secret(data_dir, lease.as_ref())?;
        let mut builder = Endpoint::builder(presets::N0);
        builder = builder.secret_key(secret_key.clone());
        if relay_disabled {
            builder = builder.relay_mode(RelayMode::Disabled);
        }
        let endpoint = builder
            .bind()
            .await
            .map_err(|e| MeshIrohError::Iroh(e.to_string()))?;
        let handler = Arc::new(Mutex::new(None));
        let protocol = MeshProtocol {
            handler: Arc::clone(&handler),
        };
        let router = Router::builder(endpoint.clone())
            .accept(PHAROS_MESH_ALPN, protocol)
            .spawn();
        // Wait briefly for local addressing without requiring global discovery.
        let _ = tokio::time::timeout(Duration::from_secs(2), endpoint.online()).await;
        Ok(Self {
            endpoint,
            router,
            secret_key,
            handler,
            lease: std::sync::Mutex::new(lease),
        })
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn endpoint_id_string(&self) -> String {
        self.endpoint.id().to_string()
    }

    /// Bind TCP with this endpoint's existing signing identity, without exporting it.
    pub async fn bind_tcp(
        &self,
        address: std::net::SocketAddr,
        allowed: Vec<EndpointId>,
    ) -> Result<crate::MeshTcpEndpoint, crate::MeshTcpError> {
        crate::MeshTcpEndpoint::bind(address, self.secret_key.clone(), allowed).await
    }

    pub fn secret_key_bytes(&self) -> [u8; 32] {
        self.secret_key.to_bytes()
    }

    /// Install the application request handler used by the accept loop.
    pub async fn set_handler<F, Fut>(&self, f: F)
    where
        F: Fn(MeshTransportExchange, EndpointId) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = MeshTransportExchange> + Send + 'static,
    {
        let boxed: MeshRequestHandler = Arc::new(move |req, id| Box::pin(f(req, id)));
        let mut guard = self.handler.lock().await;
        *guard = Some(boxed);
    }

    /// Dial peer and exchange one request/response on a fresh bi-stream.
    pub async fn exchange(
        &self,
        peer: &PeerDial,
        request: MeshTransportExchange,
        timeout: Duration,
    ) -> Result<MeshTransportExchange, MeshIrohError> {
        let addr = peer.validated_addr()?;
        let connect = self.endpoint.connect(addr, PHAROS_MESH_ALPN);
        let conn = tokio::time::timeout(timeout, connect)
            .await
            .map_err(|_| MeshIrohError::Timeout)?
            .map_err(|e| MeshIrohError::Iroh(e.to_string()))?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| MeshIrohError::Iroh(e.to_string()))?;
        let frame = MeshStreamFrame {
            kind: MeshStreamFrameKind::Request,
            header: request.header,
            body: request.body,
        };
        write_frame(&mut send, &frame).await?;
        send.finish()
            .map_err(|e| MeshIrohError::Iroh(e.to_string()))?;
        let response_frame = tokio::time::timeout(timeout, read_frame(&mut recv))
            .await
            .map_err(|_| MeshIrohError::Timeout)??;
        response_exchange(response_frame)
    }

    /// Shut the accept router down and close the endpoint.
    ///
    /// Used by tests to simulate a host going offline; safe to call from `&self`.
    pub async fn close(&self) -> Result<(), MeshIrohError> {
        self.router
            .shutdown()
            .await
            .map_err(|e| MeshIrohError::Iroh(e.to_string()))?;
        self.endpoint.close().await;
        drop(
            self.lease
                .lock()
                .map_err(|_| MeshIrohError::Iroh("endpoint lease lock poisoned".into()))?
                .take(),
        );
        Ok(())
    }

    pub async fn shutdown(self) -> Result<(), MeshIrohError> {
        self.close().await
    }
}

fn response_exchange(frame: MeshStreamFrame) -> Result<MeshTransportExchange, MeshIrohError> {
    if frame.kind != MeshStreamFrameKind::Response {
        return Err(FrameError::InvalidKind.into());
    }
    Ok(MeshTransportExchange {
        header: frame.header,
        body: frame.body,
    })
}

/// Exactly one process may bind a persisted transport identity. A lock file
/// remains on disk, but the OS releases its lease on close/process exit.
struct EndpointLease {
    _file: std::fs::File,
    first_open: bool,
}

fn acquire_endpoint_lease(data_dir: Option<&Path>) -> Result<Option<EndpointLease>, MeshIrohError> {
    let Some(dir) = data_dir else {
        return Ok(None);
    };
    std::fs::create_dir_all(dir)?;
    let path = dir.join("iroh-endpoint.lock");
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let (file, first_open) = match options.create_new(true).open(&path) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(&path)?.is_file() {
                return Err(MeshIrohError::Iroh(
                    "invalid persisted endpoint lease file".into(),
                ));
            }
            (
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)?,
                false,
            )
        }
        Err(error) => return Err(error.into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata()?.nlink() != 1 {
            return Err(MeshIrohError::Iroh(
                "invalid persisted endpoint lease file".into(),
            ));
        }
    }
    file.try_lock().map_err(|_| {
        MeshIrohError::Iroh(
            "persisted mesh endpoint is already owned or its lease is unavailable".into(),
        )
    })?;
    Ok(Some(EndpointLease {
        _file: file,
        first_open,
    }))
}

fn load_or_create_secret(
    data_dir: Option<&Path>,
    lease: Option<&EndpointLease>,
) -> Result<SecretKey, MeshIrohError> {
    let Some(dir) = data_dir else {
        return Ok(SecretKey::generate());
    };
    let path = dir.join("iroh-secret.key");
    match std::fs::read(&path) {
        Ok(bytes) => {
            if bytes.len() != 32 {
                return Err(MeshIrohError::Iroh(format!(
                    "iroh-secret.key must be 32 bytes, got {}",
                    bytes.len()
                )));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            Ok(SecretKey::from_bytes(&key))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // An existing lease inode proves this profile has already been opened.
            // Never rotate a lost key, including after an interrupted first write.
            // lstat distinguishes a missing file from a link to a missing volume.
            match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
                Ok(_) => {
                    return Err(MeshIrohError::Iroh(
                        "transport key requires explicit recovery".into(),
                    ));
                }
            }
            if !lease.is_some_and(|lease| lease.first_open) {
                return Err(MeshIrohError::Iroh(
                    "transport key requires explicit recovery".into(),
                ));
            }
            let key = SecretKey::generate();
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&path)?;
            use std::io::Write;
            file.write_all(&key.to_bytes())?;
            file.sync_all()?;
            Ok(key)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn response_direction_errors_are_protocol_errors_not_network_failures() {
        let frame = MeshStreamFrame {
            kind: MeshStreamFrameKind::Request,
            header: b"header".to_vec(),
            body: None,
        };
        assert!(matches!(
            response_exchange(frame),
            Err(MeshIrohError::Frame(FrameError::InvalidKind))
        ));
        let frame = MeshStreamFrame {
            kind: MeshStreamFrameKind::Response,
            header: b"header".to_vec(),
            body: Some(b"body".to_vec()),
        };
        assert_eq!(
            response_exchange(frame).unwrap(),
            MeshTransportExchange {
                header: b"header".to_vec(),
                body: Some(b"body".to_vec())
            }
        );
    }

    #[test]
    fn persisted_endpoint_lease_excludes_duplicates_and_releases_without_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let lease = acquire_endpoint_lease(Some(dir.path())).unwrap();
        assert!(acquire_endpoint_lease(Some(dir.path())).is_err());
        assert!(acquire_endpoint_lease(None).unwrap().is_none());
        drop(lease);
        assert!(dir.path().join("iroh-endpoint.lock").is_file());
        assert!(acquire_endpoint_lease(Some(dir.path())).is_ok());
    }

    mod persisted_identity_tests {
        use super::*;

        fn open_key(dir: &Path) -> Result<SecretKey, MeshIrohError> {
            let lease = acquire_endpoint_lease(Some(dir))?;
            load_or_create_secret(Some(dir), lease.as_ref())
        }

        #[test]
        fn restart_preserves_key_and_missing_key_requires_recovery() {
            let dir = tempfile::tempdir().unwrap();
            let first = open_key(dir.path()).unwrap().public();
            assert_eq!(open_key(dir.path()).unwrap().public(), first);
            std::fs::remove_file(dir.path().join("iroh-secret.key")).unwrap();
            assert!(
                open_key(dir.path()).is_err(),
                "lost key must not mint a different endpoint"
            );
            assert!(!dir.path().join("iroh-secret.key").exists());
        }

        #[cfg(unix)]
        #[test]
        fn dangling_key_link_does_not_create_replacement_at_its_target() {
            let dir = tempfile::tempdir().unwrap();
            let external = tempfile::tempdir().unwrap();
            let target = external.path().join("missing-secret");
            std::os::unix::fs::symlink(&target, dir.path().join("iroh-secret.key")).unwrap();
            assert!(
                open_key(dir.path()).is_err(),
                "dangling key link requires explicit recovery"
            );
            assert!(!target.exists());
            assert!(dir.path().join("iroh-secret.key").is_symlink());
        }

        #[test]
        fn interrupted_first_open_requires_recovery_without_a_new_key() {
            let dir = tempfile::tempdir().unwrap();
            drop(acquire_endpoint_lease(Some(dir.path())).unwrap());
            assert!(open_key(dir.path()).is_err());
            assert!(!dir.path().join("iroh-secret.key").exists());
        }

        #[test]
        fn moving_preserved_key_to_a_new_directory_keeps_endpoint_identity() {
            let old = tempfile::tempdir().unwrap();
            let new = tempfile::tempdir().unwrap();
            let original = open_key(old.path()).unwrap().public();
            std::fs::copy(
                old.path().join("iroh-secret.key"),
                new.path().join("iroh-secret.key"),
            )
            .unwrap();
            assert_eq!(open_key(new.path()).unwrap().public(), original);
            assert_eq!(open_key(new.path()).unwrap().public(), original);
        }

        #[test]
        fn corrupt_key_is_preserved_without_replacement() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("iroh-secret.key"), b"damaged").unwrap();
            assert!(open_key(dir.path()).is_err());
            assert_eq!(
                std::fs::read(dir.path().join("iroh-secret.key")).unwrap(),
                b"damaged"
            );
        }
    }

    #[tokio::test]
    async fn loopback_exchange_over_iroh() {
        let server = MeshIrohEndpoint::bind(None, true)
            .await
            .expect("server bind");
        let client = MeshIrohEndpoint::bind(None, true)
            .await
            .expect("client bind");
        let server_id = server.endpoint_id();
        let server_addr = server.endpoint_addr();

        server
            .set_handler(|req, _remote| async move {
                let mut header = b"echo:".to_vec();
                header.extend_from_slice(&req.header);
                MeshTransportExchange {
                    header,
                    body: req.body,
                }
            })
            .await;

        tokio::time::sleep(Duration::from_millis(200)).await;

        let response = client
            .exchange(
                &PeerDial {
                    endpoint_id: server_id,
                    addr: Some(server_addr),
                    tcp_address: None,
                },
                MeshTransportExchange {
                    header: b"hello".to_vec(),
                    body: Some(b"world".to_vec()),
                },
                Duration::from_secs(10),
            )
            .await
            .expect("exchange");
        assert_eq!(response.header, b"echo:hello");
        assert_eq!(response.body.as_deref(), Some(b"world".as_slice()));

        client.shutdown().await.ok();
        server.shutdown().await.ok();
    }

    #[tokio::test]
    async fn closed_endpoint_is_unreachable() {
        let server = MeshIrohEndpoint::bind(None, true)
            .await
            .expect("server bind");
        let client = MeshIrohEndpoint::bind(None, true)
            .await
            .expect("client bind");
        let peer = PeerDial {
            endpoint_id: server.endpoint_id(),
            addr: Some(server.endpoint_addr()),
            tcp_address: None,
        };
        server.close().await.expect("server close");
        let result = client
            .exchange(
                &peer,
                MeshTransportExchange {
                    header: b"hello".to_vec(),
                    body: None,
                },
                Duration::from_secs(2),
            )
            .await;
        assert!(result.is_err(), "closed endpoint must not accept exchanges");
        client.shutdown().await.ok();
    }
}
