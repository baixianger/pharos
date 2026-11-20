//! Actual TCP/TLS sockets with generated test identities, no Iroh endpoint or user profile.
use pharos_iroh::{
    MeshTcpEndpoint, MeshTcpError, MeshTransportExchange, SecretKey, TcpPeerAddress,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Notify,
};

fn address(endpoint: &MeshTcpEndpoint) -> TcpPeerAddress {
    let a = endpoint.local_addr();
    TcpPeerAddress {
        host: a.ip().to_string(),
        port: a.port(),
    }
}
fn request() -> MeshTransportExchange {
    MeshTransportExchange {
        header: b"owned request".to_vec(),
        body: Some(b"owned body".to_vec()),
    }
}
async fn endpoint(secret: SecretKey, allowed: Vec<pharos_iroh::EndpointId>) -> MeshTcpEndpoint {
    MeshTcpEndpoint::bind("127.0.0.1:0".parse().unwrap(), secret, allowed)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_tcp_socket_authenticates_both_existing_endpoint_identities() {
    let a = SecretKey::generate();
    let b = SecretKey::generate();
    let aid = a.public();
    let bid = b.public();
    let client = endpoint(a, vec![bid]).await;
    let server = endpoint(b, vec![aid]).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    server
        .set_handler(Arc::new(move |value, peer| {
            let observed = observed.clone();
            Box::pin(async move {
                assert_eq!(peer, aid);
                observed.fetch_add(1, Ordering::SeqCst);
                value
            })
        }))
        .await;
    let response = client
        .exchange(bid, &address(&server), request(), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(response, request());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.close().await;
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tcp_address_cannot_redirect_a_request_to_another_owner() {
    let a = SecretKey::generate();
    let b = SecretKey::generate();
    let intended = SecretKey::generate().public();
    let aid = a.public();
    let client = endpoint(a, vec![]).await;
    let server = endpoint(b, vec![aid]).await;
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
    let error = client
        .exchange(
            intended,
            &address(&server),
            request(),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, MeshTcpError::BeforeSubmission(_)),
        "wrong owner must fail before application output: {error}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "an address hint must never confer owner authority"
    );
    server.close().await;
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpaired_and_plaintext_clients_cannot_invoke_the_tcp_handler() {
    let paired = SecretKey::generate();
    let b = SecretKey::generate();
    let bid = b.public();
    let outsider = endpoint(SecretKey::generate(), vec![bid]).await;
    let server = endpoint(b, vec![paired.public()]).await;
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
    assert!(
        outsider
            .exchange(bid, &address(&server), request(), Duration::from_secs(5))
            .await
            .is_err()
    );
    let mut plain = TcpStream::connect(server.local_addr()).await.unwrap();
    let framed = pharos_iroh::encode_frame(&pharos_iroh::MeshStreamFrame {
        kind: pharos_iroh::MeshStreamFrameKind::Request,
        header: request().header,
        body: request().body,
    })
    .unwrap();
    plain.write_all(&framed).await.unwrap();
    plain.shutdown().await.unwrap();
    let mut refused = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), plain.read_to_end(&mut refused))
        .await
        .expect("plaintext connection must be closed");
    // A real paired client creates a completion barrier after both refused
    // attempts, so zero invocations is not a sleeping/racing assertion.
    let paired_client = endpoint(paired, vec![bid]).await;
    assert_eq!(
        paired_client
            .exchange(bid, &address(&server), request(), Duration::from_secs(5))
            .await
            .unwrap(),
        request()
    );
    paired_client.close().await;
    server.close().await;
    outsider.close().await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "only the authenticated paired request may execute"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_response_is_unknown_and_never_replayed_or_treated_as_unsent() {
    let a = SecretKey::generate();
    let b = SecretKey::generate();
    let aid = a.public();
    let bid = b.public();
    let client = Arc::new(endpoint(a, vec![bid]).await);
    let server = endpoint(b, vec![aid]).await;
    let started = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let (notify, count) = (started.clone(), calls.clone());
    server
        .set_handler(Arc::new(move |_, _| {
            let (notify, count) = (notify.clone(), count.clone());
            Box::pin(async move {
                count.fetch_add(1, Ordering::SeqCst);
                notify.notify_one();
                std::future::pending::<MeshTransportExchange>().await
            })
        }))
        .await;
    let (dial, to) = (client.clone(), address(&server));
    let operation = tokio::spawn(async move {
        dial.exchange(bid, &to, request(), Duration::from_secs(10))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    server.close().await;
    let error = operation.await.unwrap().unwrap_err();
    assert!(
        error.may_have_been_submitted(),
        "owner executed request before response loss: {error}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "transport must not replay automatically"
    );
    assert!(
        TcpStream::connect(server.local_addr()).await.is_err(),
        "owned listener must be closed"
    );
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_frames_and_offline_owner_are_explicitly_pre_submission_failures() {
    let a = SecretKey::generate();
    let b = SecretKey::generate();
    let bid = b.public();
    let client = endpoint(a, vec![bid]).await;
    let server = endpoint(b, vec![]).await;
    let to = address(&server);
    let empty = MeshTransportExchange {
        header: vec![],
        body: None,
    };
    assert!(
        !client
            .exchange(bid, &to, empty, Duration::from_secs(5))
            .await
            .unwrap_err()
            .may_have_been_submitted()
    );
    server.close().await;
    assert!(
        !client
            .exchange(bid, &to, request(), Duration::from_secs(5))
            .await
            .unwrap_err()
            .may_have_been_submitted()
    );
    client.close().await;
}
