//! Independent encrypted TCP Socket transport for Bonjour/Tailscale addresses.
//! Address hints never replace the exact paired public-key identity.
use crate::{
    MeshTransportExchange, PHAROS_MESH_ALPN,
    frame::{MeshStreamFrame, MeshStreamFrameKind, read_frame, write_frame},
    tcp_identity::{TcpIdentity, authenticated_peer},
    transport::MeshRequestHandler,
};
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{Arc, RwLock},
    time::Duration,
};
use thiserror::Error;
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

pub const PHAROS_NODE_READ_ALPN: &[u8] = b"pharos-node-read/1";

#[derive(Clone, Copy)]
pub(crate) enum TcpProtocol { Mesh, NodeRead }
impl TcpProtocol {
    pub(crate) fn alpn(self) -> &'static [u8] {
        match self { Self::Mesh => PHAROS_MESH_ALPN, Self::NodeRead => PHAROS_NODE_READ_ALPN }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpPeerAddress {
    pub host: String,
    pub port: u16,
}
impl TcpPeerAddress {
    pub fn validate(&self) -> Result<(), MeshTcpError> {
        if self.port == 0
            || self.host.is_empty()
            || self.host.len() > 253
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "/@?#".contains(c))
        {
            return Err(MeshTcpError::BeforeSubmission(
                "invalid TCP address hint".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Debug, Error)]
pub enum MeshTcpError {
    #[error("TCP setup: {0}")]
    Setup(String),
    #[error("TCP request was not submitted: {0}")]
    BeforeSubmission(String),
    #[error("TCP request outcome is unknown; inspect owner state before retrying: {0}")]
    OutcomeUnknown(String),
}
impl MeshTcpError {
    pub fn may_have_been_submitted(&self) -> bool {
        matches!(self, Self::OutcomeUnknown(_))
    }
}

pub struct MeshTcpEndpoint {
    identity: Arc<TcpIdentity>,
    protocol: TcpProtocol,
    allowed: Arc<RwLock<Vec<EndpointId>>>,
    address: SocketAddr,
    handler: Arc<Mutex<Option<MeshRequestHandler>>>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}
impl MeshTcpEndpoint {
    /// The caller supplies the same node secret and paired IDs used by Iroh.
    /// Binding does not read/create another identity or modify a user profile.
    pub async fn bind(
        address: SocketAddr,
        secret: SecretKey,
        allowed: Vec<EndpointId>,
    ) -> Result<Self, MeshTcpError> {
        Self::bind_protocol(address, secret, allowed, TcpProtocol::Mesh).await
    }
    /// Dedicated authenticated Node read transport, isolated from mesh ALPN.
    pub async fn bind_node_read(address: SocketAddr, secret: SecretKey, allowed: Vec<EndpointId>) -> Result<Self, MeshTcpError> {
        Self::bind_protocol(address, secret, allowed, TcpProtocol::NodeRead).await
    }
    async fn bind_protocol(address: SocketAddr, secret: SecretKey, allowed: Vec<EndpointId>, protocol: TcpProtocol) -> Result<Self, MeshTcpError> {
        let identity = Arc::new(TcpIdentity::new(secret));
        let allowed = Arc::new(RwLock::new(allowed));
        let config = identity
            .server(allowed.clone(), protocol)
            .map_err(|e| MeshTcpError::Setup(e.to_string()))?;
        let listener = TcpListener::bind(address)
            .await
            .map_err(|e| MeshTcpError::Setup(e.to_string()))?;
        let address = listener
            .local_addr()
            .map_err(|e| MeshTcpError::Setup(e.to_string()))?;
        let acceptor = TlsAcceptor::from(config);
        let handler = Arc::new(Mutex::new(None));
        let serve_handler = handler.clone();
        let (stop, mut stopped) = watch::channel(false);
        let serving_allowed = allowed.clone();
        let task = tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(16));
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _=stopped.changed()=>break,
                    Some(_)=connections.join_next()=>{},
                    accepted=listener.accept()=> {
                        let Ok((stream,_))=accepted else {break;};
                        let Ok(permit)=permits.clone().try_acquire_owned() else {continue;};
                        let (acceptor,handler,allowed)=(acceptor.clone(),serve_handler.clone(),serving_allowed.clone());
                        connections.spawn(async move {
                            let _permit=permit;
                            let _=serve(stream,acceptor,handler,allowed,protocol).await;
                        });
                    }
                }
            }
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        });
        Ok(Self {
            identity,
            protocol,
            allowed,
            address,
            handler,
            stop,
            task: Mutex::new(Some(task)),
        })
    }
    /// Replace authenticated peer keys without rebinding the listener or changing identity.
    /// RPC dispatch must still check its current group/epoch and peer authorization.
    pub fn replace_allowed_peers(&self, peers: Vec<EndpointId>) -> Result<(), MeshTcpError> {
        *self
            .allowed
            .write()
            .map_err(|_| MeshTcpError::Setup("paired TCP keys lock poisoned".into()))? = peers;
        Ok(())
    }
    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }
    pub async fn set_handler(&self, handler: MeshRequestHandler) {
        *self.handler.lock().await = Some(handler);
    }

    /// One request, one response, one bounded deadline. No redirect or retry.
    /// TLS failure is pre-submit; any failure after starting frame output is
    /// unknown and must never trigger blind replay over a different route.
    pub async fn exchange(
        &self,
        peer: EndpointId,
        address: &TcpPeerAddress,
        request: MeshTransportExchange,
        deadline: Duration,
    ) -> Result<MeshTransportExchange, MeshTcpError> {
        address.validate()?;
        crate::frame::validate(
            request.header.len(),
            request.body.as_ref().map_or(0, Vec::len),
        )
        .map_err(|e| MeshTcpError::BeforeSubmission(e.to_string()))?;
        if *self.stop.borrow() {
            return Err(MeshTcpError::BeforeSubmission("endpoint closed".into()));
        }
        let config = self
            .identity
            .client(peer, self.protocol)
            .map_err(|e| MeshTcpError::BeforeSubmission(e.to_string()))?;
        let mut submitted = false;
        let result = tokio::time::timeout(deadline, async {
            let stream = TcpStream::connect((address.host.as_str(), address.port))
                .await
                .map_err(|e| e.to_string())?;
            stream.set_nodelay(true).map_err(|e| e.to_string())?;
            let name = rustls::pki_types::ServerName::try_from("pharos.invalid")
                .map_err(|e| e.to_string())?;
            let mut tls = TlsConnector::from(config)
                .connect(name, stream)
                .await
                .map_err(|e| e.to_string())?;
            if tls.get_ref().1.alpn_protocol() != Some(self.protocol.alpn()) {
                return Err("wrong mesh ALPN".into());
            }
            submitted = true;
            write_frame(
                &mut tls,
                &MeshStreamFrame {
                    kind: MeshStreamFrameKind::Request,
                    header: request.header,
                    body: request.body,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            tls.flush().await.map_err(|e| e.to_string())?;
            let frame = read_frame(&mut tls).await.map_err(|e| e.to_string())?;
            if frame.kind != MeshStreamFrameKind::Response {
                return Err("expected a response frame".into());
            }
            Ok(MeshTransportExchange {
                header: frame.header,
                body: frame.body,
            })
        })
        .await;
        result
            .unwrap_or_else(|_| Err("deadline exceeded".into()))
            .map_err(|message| {
                if submitted {
                    MeshTcpError::OutcomeUnknown(message)
                } else {
                    MeshTcpError::BeforeSubmission(message)
                }
            })
    }
    pub async fn close(&self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.lock().await.take() {
            let _ = task.await;
        }
    }
}
impl Drop for MeshTcpEndpoint {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

async fn serve(
    stream: TcpStream,
    acceptor: TlsAcceptor,
    handler: Arc<Mutex<Option<MeshRequestHandler>>>,
    allowed: Arc<RwLock<Vec<EndpointId>>>,
    protocol: TcpProtocol,
) -> Result<(), String> {
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    let mut tls = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream))
        .await
        .map_err(|_| "TLS handshake deadline")?
        .map_err(|e| e.to_string())?;
    if tls.get_ref().1.alpn_protocol() != Some(protocol.alpn()) {
        return Err("wrong mesh ALPN".into());
    }
    let remote = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|cert| {
            allowed
                .read()
                .ok()
                .and_then(|keys| authenticated_peer(cert, &keys))
        })
        .ok_or("unpaired client identity")?;
    let request = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut tls))
        .await
        .map_err(|_| "frame deadline")?
        .map_err(|e| e.to_string())?;
    if request.kind != MeshStreamFrameKind::Request {
        return Err("expected a request frame".into());
    }
    // A client may finish TLS before a pairing change and send its frame
    // afterward. A cached certificate/session must not preserve revoked access.
    if !allowed
        .read()
        .map_err(|_| "paired TCP keys lock poisoned")?
        .contains(&remote)
    {
        return Err("peer was revoked before RPC dispatch".into());
    }
    let callback = handler.lock().await.clone().ok_or("no mesh handler")?;
    let response_future = callback(
        MeshTransportExchange {
            header: request.header,
            body: request.body,
        },
        remote,
    );
    let response = match protocol {
        TcpProtocol::Mesh => response_future.await,
        TcpProtocol::NodeRead => tokio::time::timeout(Duration::from_secs(20), response_future).await.map_err(|_| "handler deadline")?,
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        write_frame(
            &mut tls,
            &MeshStreamFrame {
                kind: MeshStreamFrameKind::Response,
                header: response.header,
                body: response.body,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        tls.shutdown().await.map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "response deadline")?
}

#[cfg(test)]
mod node_read_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn node_read_is_authenticated_and_isolated_from_mesh() {
        let server_key = SecretKey::generate();
        let server_id = server_key.public();
        let client_key = SecretKey::generate();
        let client_id = client_key.public();
        let server = MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(), server_key, vec![client_id]).await.unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        server.set_handler(Arc::new(move |message, peer| {
            let count = count.clone();
            Box::pin(async move { assert_eq!(peer, client_id); count.fetch_add(1, Ordering::SeqCst); message })
        })).await;
        let client = MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(), client_key.clone(), vec![server_id]).await.unwrap();
        let mesh = MeshTcpEndpoint::bind("127.0.0.1:0".parse().unwrap(), client_key, vec![server_id]).await.unwrap();
        let stranger = MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(), SecretKey::generate(), vec![server_id]).await.unwrap();
        let address = TcpPeerAddress { host: "127.0.0.1".into(), port: server.local_addr().port() };
        let request = || MeshTransportExchange { header: b"node read".to_vec(), body: None };
        assert_eq!(client.exchange(server_id, &address, request(), Duration::from_secs(3)).await.unwrap().header, b"node read");
        assert!(mesh.exchange(server_id, &address, request(), Duration::from_secs(3)).await.is_err());
        assert!(stranger.exchange(server_id, &address, request(), Duration::from_secs(3)).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mesh_server_key = SecretKey::generate();
        let mesh_id = mesh_server_key.public();
        let mesh_server = MeshTcpEndpoint::bind("127.0.0.1:0".parse().unwrap(), mesh_server_key, vec![client_id]).await.unwrap();
        let mesh_address = TcpPeerAddress { host: "127.0.0.1".into(), port: mesh_server.local_addr().port() };
        assert!(client.exchange(mesh_id, &mesh_address, request(), Duration::from_secs(3)).await.is_err());
        client.close().await; mesh.close().await; stranger.close().await; server.close().await; mesh_server.close().await;
    }

    #[tokio::test]
    async fn node_read_abandons_a_stalled_handler() {
        let server_key = SecretKey::generate();
        let server_id = server_key.public();
        let client_key = SecretKey::generate();
        let server = MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(), server_key, vec![client_key.public()]).await.unwrap();
        let invoked = Arc::new(AtomicUsize::new(0));
        let seen = invoked.clone();
        server.set_handler(Arc::new(move |_, _| { seen.fetch_add(1, Ordering::SeqCst); Box::pin(std::future::pending()) })).await;
        let client = MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(), client_key, vec![server_id]).await.unwrap();
        let address = TcpPeerAddress { host: "127.0.0.1".into(), port: server.local_addr().port() };
        let started = tokio::time::Instant::now();
        let result = client.exchange(server_id, &address, MeshTransportExchange { header: b"wait".to_vec(), body: None }, Duration::from_secs(25)).await;
        assert!(matches!(result, Err(MeshTcpError::OutcomeUnknown(_))));
        assert_eq!(invoked.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() >= Duration::from_secs(19) && started.elapsed() < Duration::from_secs(24));
        client.close().await; server.close().await;
    }
}
