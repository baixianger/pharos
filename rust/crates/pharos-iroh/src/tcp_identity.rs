//! TLS 1.3 RFC7250 authentication pinned to existing paired Iroh public keys.
//! No CA, DNS name, discovery record or second secret grants peer authority.
use iroh::{EndpointId, SecretKey};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureAlgorithm, SignatureScheme,
    client::{
        AlwaysResolvesClientRawPublicKeys,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, verify_tls13_signature_with_raw_key},
    pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime, alg_id},
    server::{
        AlwaysResolvesServerRawPublicKeys,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::{CertifiedKey, Signer, SigningKey, public_key_to_spki},
};
use std::{fmt, sync::Arc};

#[derive(Clone)]
struct IdentityKey(SecretKey);
impl fmt::Debug for IdentityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IdentityKey(<redacted>)")
    }
}
impl SigningKey for IdentityKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered
            .contains(&SignatureScheme::ED25519)
            .then(|| Box::new(self.clone()) as Box<dyn Signer>)
    }
    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        Some(spki(self.0.public()))
    }
    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ED25519
    }
}
impl Signer for IdentityKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        Ok(self.0.sign(message).to_bytes().to_vec())
    }
    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::ED25519
    }
}
fn spki(id: EndpointId) -> SubjectPublicKeyInfoDer<'static> {
    public_key_to_spki(&alg_id::ED25519, id.as_bytes())
}
#[derive(Debug)]
struct PinnedKeys {
    keys: Vec<(EndpointId, SubjectPublicKeyInfoDer<'static>)>,
    provider: Arc<CryptoProvider>,
}
impl PinnedKeys {
    fn new(ids: &[EndpointId], provider: Arc<CryptoProvider>) -> Self {
        Self {
            keys: ids.iter().map(|id| (*id, spki(*id))).collect(),
            provider,
        }
    }
    fn verify(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
    ) -> Result<(), Error> {
        if !intermediates.is_empty()
            || !self
                .keys
                .iter()
                .any(|(_, key)| key.as_ref() == cert.as_ref())
        {
            return Err(Error::General(
                "peer public key is not paired for this connection".into(),
            ));
        }
        Ok(())
    }
}
macro_rules! signature_verification {
    () => {
        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Err(Error::General("mesh TCP requires TLS 1.3".into()))
        }
        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            if signature.scheme != SignatureScheme::ED25519 {
                return Err(Error::General("mesh peer must use Ed25519".into()));
            }
            verify_tls13_signature_with_raw_key(
                message,
                &SubjectPublicKeyInfoDer::from(cert.as_ref()),
                signature,
                &self.provider.signature_verification_algorithms,
            )
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![SignatureScheme::ED25519]
        }
        fn requires_raw_public_keys(&self) -> bool {
            true
        }
    };
}
impl ServerCertVerifier for PinnedKeys {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.verify(cert, intermediates)?;
        Ok(ServerCertVerified::assertion())
    }
    signature_verification!();
}
impl ClientCertVerifier for PinnedKeys {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.verify(cert, intermediates)?;
        Ok(ClientCertVerified::assertion())
    }
    signature_verification!();
}

/// A TLS signing handle over the node's existing secret; no key is exported.
pub(crate) struct TcpIdentity {
    key: Arc<CertifiedKey>,
    provider: Arc<CryptoProvider>,
}
impl TcpIdentity {
    pub(crate) fn new(secret: SecretKey) -> Self {
        let public = spki(secret.public());
        let key = CertifiedKey::new(
            vec![CertificateDer::from(public.as_ref().to_vec())],
            Arc::new(IdentityKey(secret)),
        );
        Self {
            key: Arc::new(key),
            provider: Arc::new(rustls::crypto::ring::default_provider()),
        }
    }
    pub(crate) fn server(&self, allowed: &[EndpointId]) -> Result<Arc<ServerConfig>, Error> {
        let mut config = ServerConfig::builder_with_provider(self.provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(PinnedKeys::new(allowed, self.provider.clone())))
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(
                self.key.clone(),
            )));
        config.alpn_protocols = vec![super::PHAROS_MESH_ALPN.to_vec()];
        config.send_tls13_tickets = 0;
        config.max_early_data_size = 0;
        Ok(Arc::new(config))
    }
    pub(crate) fn client(&self, expected: EndpointId) -> Result<Arc<ClientConfig>, Error> {
        let mut config = ClientConfig::builder_with_provider(self.provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedKeys::new(
                &[expected],
                self.provider.clone(),
            )))
            .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(
                self.key.clone(),
            )));
        config.alpn_protocols = vec![super::PHAROS_MESH_ALPN.to_vec()];
        config.enable_sni = false;
        config.resumption = rustls::client::Resumption::disabled();
        config.enable_early_data = false;
        Ok(Arc::new(config))
    }
}
pub(crate) fn authenticated_peer(
    cert: &CertificateDer<'_>,
    allowed: &[EndpointId],
) -> Option<EndpointId> {
    allowed
        .iter()
        .copied()
        .find(|id| spki(*id).as_ref() == cert.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MeshStreamFrame, MeshStreamFrameKind, MeshTcpEndpoint, read_frame, write_frame};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::io::AsyncWriteExt;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_known_public_key_without_its_private_key_cannot_authenticate() {
        let paired = SecretKey::generate();
        let attacker = SecretKey::generate();
        let server_key = SecretKey::generate();
        let server_id = server_key.public();
        let server = MeshTcpEndpoint::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_key,
            vec![paired.public()],
        )
        .await
        .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        server
            .set_handler(Arc::new(move |value, _| {
                let observed = observed.clone();
                Box::pin(async move {
                    observed.fetch_add(1, Ordering::SeqCst);
                    value
                })
            }))
            .await;
        // Present the trusted SPKI but sign the TLS transcript with a different
        // key. Matching public bytes alone must not satisfy mutual TLS.
        let fake = TcpIdentity {
            key: Arc::new(CertifiedKey::new(
                vec![CertificateDer::from(
                    spki(paired.public()).as_ref().to_vec(),
                )],
                Arc::new(IdentityKey(attacker)),
            )),
            provider: Arc::new(rustls::crypto::ring::default_provider()),
        };
        let attempted = tokio::time::timeout(Duration::from_secs(5), async {
            let socket = tokio::net::TcpStream::connect(server.local_addr())
                .await
                .map_err(|e| e.to_string())?;
            let mut tls = tokio_rustls::TlsConnector::from(fake.client(server_id).unwrap())
                .connect(ServerName::try_from("pharos.invalid").unwrap(), socket)
                .await
                .map_err(|e| e.to_string())?;
            write_frame(
                &mut tls,
                &MeshStreamFrame {
                    kind: MeshStreamFrameKind::Request,
                    header: b"forged identity request".to_vec(),
                    body: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            tls.flush().await.map_err(|e| e.to_string())?;
            read_frame(&mut tls).await.map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        assert!(
            attempted.is_err(),
            "public identity without its signing key must be refused"
        );
        server.close().await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a forged TLS identity cannot reach an application handler"
        );
    }
}
