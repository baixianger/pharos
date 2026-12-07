#![cfg(feature = "server-identity")]
//! Real loopback HTTP and SQLite, with synthetic identities and membership authority.
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use ed25519_dalek::{Signer, SigningKey};
use pharos_api::identity::ServerPrincipal;
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantCatalog,
    collaboration::{ChatActor, ChatActorKind},
    nodes::NodeStore,
    tenant_access::{MembershipAuthority, TenantAccess},
    tenant_directory::{Directory, PublishedSession},
};
use pharos_server_http::{
    native_human::router as native_router,
    server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default)]
struct Authority(
    Arc<Mutex<HashMap<(String, String), String>>>,
    Arc<std::sync::atomic::AtomicBool>,
);
impl MembershipAuthority for Authority {
    type Error = ();
    async fn membership_id(&self, p: &str, o: &str) -> Result<Option<String>, ()> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(());
        }
        Ok(self.0.lock().unwrap().get(&(p.into(), o.into())).cloned())
    }
    async fn is_member(&self, p: &str, o: &str) -> Result<bool, ()> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(());
        }
        Ok(self.0.lock().unwrap().contains_key(&(p.into(), o.into())))
    }
    async fn organizations_for(&self, p: &str) -> Result<Vec<String>, ()> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(user, _)| user == p)
            .map(|(_, org)| org.clone())
            .collect())
    }
}
struct Sessions;
#[async_trait]
impl SessionAuthenticator for Sessions {
    async fn authenticate(&self, h: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
        let cookie = h
            .get(header::COOKIE)
            .and_then(|x| x.to_str().ok())
            .ok_or(ReadError::Unauthenticated)?;
        let p = cookie
            .strip_prefix("fixture=")
            .ok_or(ReadError::Unauthenticated)?;
        if !["alice", "bob", "carol"].contains(&p) {
            return Err(ReadError::Unauthenticated);
        }
        Ok(ServerPrincipal { id: p.into(), display_name: None })
    }
}
fn actor(p: &str, m: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: p.into(),
        owner_principal_id: p.into(),
        membership_instance: m.into(),
        session_ref: None,
    }
}
fn enroll(
    nodes: &NodeStore,
    tenant: &str,
    principal: &str,
    membership: &str,
    seed: u8,
) -> (String, String) {
    let challenge = nodes
        .challenge(tenant, principal, "https://fixture.test")
        .unwrap();
    let key = SigningKey::from_bytes(&[seed; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: "https://fixture.test".into(),
        tenant: tenant.into(),
        principal: principal.into(),
        challenge_id: challenge.id,
        nonce: challenge.nonce,
        expires_at: challenge.expires_at,
        local_node_id: format!("fixture-node-{seed}"),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let (binding, token) = nodes
        .enroll(
            tenant,
            principal,
            "https://fixture.test",
            &proof,
            &signature,
            membership,
        )
        .unwrap();
    (binding.node_id, token)
}

// Staged only: install as tests/native_human_server_crash.rs after review.
// Child and parent are the same test binary; all roots and identities synthetic.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "launched only by ephemeral_server_process_crash_fences_volatile_answers"]
async fn native_ephemeral_server_child() {
    use pharos_server::{
        maintenance::NativeHumanExclusiveLease, native_human_queue::SecretTransitService,
    };
    use pharos_server_http::native_human::router_with_ephemeral_service;
    let root =
        std::path::PathBuf::from(std::env::var_os("PHAROS_SYNTHETIC_SERVER_ROOT").expect("root"));
    let ready =
        std::path::PathBuf::from(std::env::var_os("PHAROS_SYNTHETIC_SERVER_READY").expect("ready"));
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let catalog = TenantCatalog::open(root.join("catalog")).unwrap();
    let access = TenantAccess::open(catalog, root.join("mapping.sqlite"), authority).unwrap();
    let nodes = NodeStore::open(root.join("nodes.sqlite")).unwrap();
    let service = Arc::new(
        SecretTransitService::new(NativeHumanExclusiveLease::acquire(&root).unwrap(), 4, 65536)
            .unwrap(),
    );
    let app = router_with_ephemeral_service(
        Arc::new(IdentityTenantBridge {
            sessions: Sessions,
            tenants: access,
        }),
        nodes,
        ["https://fixture.test".to_owned()].into_iter().collect(),
        Arc::new(pharos_server::native_human_read::Relay::default()),
        Some(service),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(ready)
        .unwrap();
    write!(file, "http://{addr}").unwrap();
    file.sync_all().unwrap();
    axum::serve(listener, app).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires synthetic Node fixture and actual CLI binaries"]
async fn ephemeral_server_process_crash_fences_volatile_answers() {
    use pharos_server::{
        maintenance::ExclusiveMaintenanceLease, native_human_queue::migrate_v1_to_v2,
    };
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn spawn(root: &std::path::Path, ready: &std::path::Path) -> (OwnedChild, String) {
        let log = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(ready.with_extension("log"))
            .unwrap();
        let logerr = log.try_clone().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_ephemeral_server_child",
                "--ignored",
                "--nocapture",
            ])
            .env("PHAROS_SYNTHETIC_SERVER_ROOT", root)
            .env("PHAROS_SYNTHETIC_SERVER_READY", ready)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(logerr))
            .spawn()
            .unwrap();
        let mut child = OwnedChild(child);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(url) = std::fs::read_to_string(ready) {
                if url
                    .strip_prefix("http://")
                    .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
                    .is_some_and(|address| address.ip().is_loopback() && address.port() != 0)
                {
                    return (child, url);
                }
            }
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "synthetic server exited before ready"
            );
            assert!(
                Instant::now() < deadline,
                "synthetic server readiness timeout"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn kill(child: &mut OwnedChild) {
        child.0.kill().unwrap();
        let status = child.0.wait().unwrap();
        assert!(!status.success());
    }
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    let channel = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "crash", "Channel")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 49);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![channel.clone()],
        })
        .unwrap();
    rt.native_human_queue_v2().unwrap();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let ready1 = root.path().join("ready-1");
    let (mut server, url) = spawn(root.path(), &ready1);
    let mut base = format!("{url}/api/v1/tenants/{}", tenant.as_str());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let owner_example =
        std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE").expect("synthetic owner binary");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI").expect("CLI binary");
    let local_grant = root.path().join("local-grant.json");
    let owner_token = root.path().join("owner-token");
    let device = root.path().join("device.json");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    let private = |path: &std::path::Path, value: &str| {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    private(&local_grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":now+300,"tenant":tenant.as_str(),"channel":channel,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&owner_token, "synthetic-owner-token");
    let owner_log = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(root.path().join("owner.log"))
        .unwrap();
    let mut owner = OwnedChild(
        Command::new(owner_example)
            .arg(root.path().join("node"))
            .arg(&local_grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(owner_log))
            .spawn()
            .unwrap(),
    );
    let stdout = owner.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(result.map(|_| line));
    });
    let owner_ready = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("owner readiness")
        .expect("owner output");
    private(&root.path().join("owner-ready.log"), &owner_ready);
    let info: serde_json::Value = serde_json::from_str(&owner_ready).unwrap();
    let owner_url = info["base"].as_str().unwrap().to_owned();
    assert!(
        owner_url
            .strip_prefix("http://")
            .and_then(|v| v.strip_suffix('/'))
            .and_then(|v| v.parse::<std::net::SocketAddr>().ok())
            .is_some_and(|v| v.ip().is_loopback() && v.port() != 0)
    );
    assert!(
        info["cards"]
            .as_array()
            .is_some_and(|cards| !cards.is_empty()),
        "owner must expose synthetic cards"
    );
    let grant=http.put(format!("{base}/nodes/me/hitl-grants/g1")).bearer_auth(&token).json(&serde_json::json!({"revision":1,"channelId":channel,"sessionRef":"shared","expiresAt":now+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]})).send().await.unwrap();
    assert_eq!(grant.status(), 200);
    // Two iterations use distinct operations/cards. The second starts before SIGKILL.
    for (index, started) in [(1, false), (2, true)] {
        let id = format!("card-{index}");
        let op = format!("op-{index}");
        let scope = serde_json::json!({"channelId":channel,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":id,"revision":1,"fingerprint":"fixture-fence"});
        assert_eq!(
            http.post(format!("{base}/nodes/me/hitl-cards"))
                .bearer_auth(&token)
                .json(&scope)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let req = http
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(req.status(), 200);
        let rid = req.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        let claim = http
            .post(format!("{base}/nodes/me/hitl/read/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(claim.status(), 200);
        let epoch = claim.json::<serde_json::Value>().await.unwrap()["request"]["epoch"]
            .as_i64()
            .unwrap();
        let card = serde_json::json!({"epoch":epoch,"card":{"kind":"question","interactionId":id,"revision":1,"fingerprint":"fixture-fence","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"secret","prompt":"Password","secret":true,"allowFreeText":true},{"id":"other","prompt":"Other","allowFreeText":true}]}}});
        assert_eq!(
            http.post(format!("{base}/nodes/me/hitl/read/{rid}/response"))
                .bearer_auth(&token)
                .json(&card)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            http.get(format!("{base}/human-board/native/read/{rid}"))
                .header("cookie", "fixture=alice")
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let mut answer = scope.clone();
        answer["operationId"] = serde_json::json!(op);
        answer["readRequestId"] = serde_json::json!(rid);
        let current = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        answer["expiresAt"] = serde_json::json!(current + 20);
        answer["transitMode"] = serde_json::json!("ephemeral");
        answer["answer"] = serde_json::json!({"outcome":"answered","answers":[{"questionId":"secret","text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","text":"SYNTHETIC_EPHEMERAL_OTHER"}]});
        assert_eq!(
            http.post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&answer)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let command = http
            .post(format!("{base}/nodes/me/hitl/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(command.status(), 200);
        let command = command.json::<serde_json::Value>().await.unwrap();
        assert_eq!(command["command"]["transitMode"], "ephemeral");
        let leased = command["command"]["leaseEpoch"].as_i64().unwrap();
        if started {
            assert_eq!(
                http.post(format!("{base}/nodes/me/hitl/{op}/start"))
                    .bearer_auth(&token)
                    .json(&serde_json::json!({"leaseEpoch":leased}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        kill(&mut server);
        let ready = root.path().join(format!("ready-{}", index + 1));
        let (next, next_url) = spawn(root.path(), &ready);
        server = next;
        let newbase = format!("{next_url}/api/v1/tenants/{}", tenant.as_str());
        let state = http
            .post(format!("{newbase}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&token)
            .json(&serde_json::json!({"leaseEpoch":leased}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        let state = state.json::<serde_json::Value>().await.unwrap();
        assert_eq!(state["state"], if started { "unknown" } else { "not_sent" });
        let retry = http
            .post(format!("{newbase}/nodes/me/hitl/{op}/start"))
            .bearer_auth(&token)
            .json(&serde_json::json!({"leaseEpoch":leased}))
            .send()
            .await
            .unwrap();
        assert_eq!(retry.status(), 409);
        assert_eq!(retry.headers().get(reqwest::header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(retry.json::<serde_json::Value>().await.unwrap(), serde_json::json!({"error":"unavailable"}));
        let pending = http
            .post(format!("{newbase}/nodes/me/hitl/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert!(pending["command"].is_null());
        private(&device,&serde_json::json!({"base":format!("{next_url}/"),"origin":format!("{next_url}/"),"credential":token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let log = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(root.path().join(format!("worker-{index}.log")))
            .unwrap();
        let mut worker = OwnedChild(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&local_grant)
                .arg("--owner-base")
                .arg(&owner_url)
                .arg("--owner-token-file")
                .arg(&owner_token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdout(Stdio::from(log.try_clone().unwrap()))
                .stderr(Stdio::from(log))
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = worker.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "worker timeout");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let count = http
            .get(format!("{owner_url}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap();
        assert_eq!(count.status(), 200);
        assert_eq!(
            count.json::<serde_json::Value>().await.unwrap()["effects"],
            0
        );
        base = newbase;
    }
    kill(&mut server);
    kill(&mut owner);
    assert!(root.path().join("owner.log").is_file());
    assert!(root.path().join("owner-ready.log").is_file());
    assert!(
        journal.join("hitl-worker.lock").is_file(),
        "actual worker must have opened journal"
    );
    assert!(
        std::fs::read_dir(&journal).unwrap().all(|entry| {
            let path = entry.unwrap().path();
            !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("hitl-") && name.ends_with(".json"))
        }),
        "empty claim must not create an operation journal"
    );
    for index in 1..=2 {
        assert!(root.path().join(format!("worker-{index}.log")).is_file());
    }
    for index in 1..=3 {
        assert!(root.path().join(format!("ready-{index}.log")).is_file());
    }
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    for (i, suffix) in ["", "-wal", "-journal", "-shm"].iter().enumerate() {
        let path = std::path::PathBuf::from(format!("{}{suffix}", db.display()));
        let bytes = match std::fs::read(&path) {
            Ok(v) => v,
            Err(e) if i > 0 && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("artifact {}: {e}", path.display()),
        };
        if i == 0 {
            assert!(!bytes.is_empty());
        }
        for marker in [
            b"SYNTHETIC_EPHEMERAL_SECRET".as_slice(),
            b"SYNTHETIC_EPHEMERAL_OTHER".as_slice(),
            b"8d58b9b2f53ad285dd2389074d291884324a13c4ad9ba9dffb6959d60bc3355c".as_slice(),
            b"02882487612751e6925696bc225f2190a6dbd5ea03aaed47e385ea23eaa207ad".as_slice(),
        ] {
            let raw = if marker.len() == 64 {
                Some(hex::decode(marker).unwrap())
            } else {
                None
            };
            assert!(!bytes.windows(marker.len()).any(|w| w == marker));
            if let Some(raw) = raw {
                assert!(!bytes.windows(raw.len()).any(|w| w == raw));
            }
        }
    }
    fn scan_tree(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let ty = entry.file_type().unwrap();
            if ty.is_dir() {
                scan_tree(&entry.path());
                continue;
            }
            assert!(ty.is_file(), "unexpected synthetic artifact type");
            let bytes = std::fs::read(entry.path()).expect("read synthetic artifact");
            if entry.path().extension().is_some_and(|s| s == "log") {
                assert!(bytes.len() <= 65536, "fixture log exceeded bound");
            }
            for marker in [
                b"SYNTHETIC_EPHEMERAL_SECRET".as_slice(),
                b"SYNTHETIC_EPHEMERAL_OTHER".as_slice(),
                b"8d58b9b2f53ad285dd2389074d291884324a13c4ad9ba9dffb6959d60bc3355c".as_slice(),
                b"02882487612751e6925696bc225f2190a6dbd5ea03aaed47e385ea23eaa207ad".as_slice(),
            ] {
                assert!(!bytes.windows(marker.len()).any(|w| w == marker));
                if marker.len() == 64 {
                    let digest = hex::decode(marker).unwrap();
                    assert!(!bytes.windows(digest.len()).any(|w| w == digest));
                }
            }
        }
    }
    scan_tree(root.path());
}
