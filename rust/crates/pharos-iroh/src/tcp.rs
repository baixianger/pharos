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
        let identity = Arc::new(TcpIdentity::new(secret));
        let allowed = Arc::new(RwLock::new(allowed));
        let config = identity
            .server(allowed.clone())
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
                            let _=serve(stream,acceptor,handler,allowed).await;
                        });
                    }
                }
            }
            connections.abort_all();
            while connections.join_next().await.is_some() {}
        });
        Ok(Self {
            identity,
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
            .client(peer)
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
            if tls.get_ref().1.alpn_protocol() != Some(PHAROS_MESH_ALPN) {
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
) -> Result<(), String> {
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    let mut tls = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream))
        .await
        .map_err(|_| "TLS handshake deadline")?
        .map_err(|e| e.to_string())?;
    if tls.get_ref().1.alpn_protocol() != Some(PHAROS_MESH_ALPN) {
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
    let response = callback(
        MeshTransportExchange {
            header: request.header,
            body: request.body,
        },
        remote,
    )
    .await;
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
