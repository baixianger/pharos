//! Reproduction fixture for CURRENT HTTP catchalls; not yet run.
//! All roots, users and credentials are synthetic and local to this test.
use axum::http::header;
use better_auth::{prelude::HttpMethod, server_api::EndpointInput};
use pharos_server::{
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    identity::{SignupPolicy, build_auth_with_policy, invitations::InvitationStore},
};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ORIGIN: &str = "https://pharos.constpi.com";
const PASSWORD: &str = "SyntheticFixturePassword123!";
struct ServerGuard(Option<tokio::task::JoinHandle<()>>);
impl Drop for ServerGuard {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}
struct RestoreFile {
    original: PathBuf,
    temporary: PathBuf,
}
impl RestoreFile {
    fn remove_for_fixture(path: &Path) -> Self {
        for suffix in ["-wal", "-shm", "-journal"] {
            assert!(
                !PathBuf::from(format!("{}{}", path.display(), suffix)).exists(),
                "unexpected SQLite sidecar"
            );
        }
        let temporary = path.with_extension("fixture-held");
        assert!(!temporary.exists());
        std::fs::rename(path, &temporary).unwrap();
        Self {
            original: path.to_owned(),
            temporary,
        }
    }
    fn restore(self) {
        std::fs::rename(&self.temporary, &self.original).unwrap();
    }
}
impl Drop for RestoreFile {
    fn drop(&mut self) {
        if self.temporary.exists() && !self.original.exists() {
            let _ = std::fs::rename(&self.temporary, &self.original);
        }
    }
}
async fn cookie(client: &reqwest::Client, base: &str, email: &str) -> String {
    let response = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, ORIGIN)
        .json(&json!({"email":email,"password":PASSWORD}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap()
        .to_owned()
}
async fn invite(
    client: &reqwest::Client,
    base: &str,
    tenant: &str,
    owner_cookie: &str,
    email: &str,
) -> String {
    let response = client
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, owner_cookie)
        .json(&json!({"email":email,"role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    body["acceptLink"]
        .as_str()
        .and_then(|s| s.split_once("#token="))
        .map(|(_, t)| t.to_owned())
        .unwrap()
}
async fn accept(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    cookie: Option<&str>,
) -> reqwest::Response {
    let mut req = client
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, ORIGIN)
        .json(&json!({"token":token,"name":"Synthetic Person","password":PASSWORD}));
    if let Some(cookie) = cookie {
        req = req.header(header::COOKIE, cookie)
    }
    req.send().await.unwrap()
}
#[derive(Debug)]
struct Observation {
    status: u16,
    no_store: bool,
    body_complete: bool,
    code: &'static str,
}
async fn observe(mut response: reqwest::Response) -> Observation {
    let status = response.status().as_u16();
    let no_store = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        == Some("no-store");
    let mut bytes = Vec::new();
    let body_complete = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > 4096 {
                    break false;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break true,
            Err(_) => break false,
        }
    };
    let parsed = serde_json::from_slice::<Value>(&bytes).ok();
    let code = match parsed.as_ref().and_then(|v| v["error"]["code"].as_str()) {
        Some("unavailable") => "unavailable",
        Some("invitationInvalid") => "invitationInvalid",
        Some("invitationAcceptanceInProgress") => "invitationAcceptanceInProgress",
        _ => "other",
    };
    Observation {
        status,
        no_store,
        body_complete,
        code,
    }
}
async fn accepted_member(
    handles: &pharos_server::bootstrap::BootstrapHandles,
    store: &InvitationStore,
    token: &str,
    email: &str,
    org: &str,
) -> bool {
    let accepted = store
        .lookup(token)
        .map(|v| v.status == "accepted")
        .unwrap_or(false);
    let principal = handles
        .identity
        .user_id_for_email(email)
        .await
        .ok()
        .flatten();
    let role = if let Some(id) = principal {
        handles
            .identity
            .memberships()
            .role(&id, org)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    accepted
        && role
            .as_deref()
            .is_some_and(|roles| roles.split(',').any(|r| r.trim() == "member"))
}
fn pending(conn: &rusqlite::Connection, email: &str) -> bool {
    conn.query_row(
        "SELECT status='pending' FROM invitations WHERE email=?1",
        [email],
        |r| r.get(0),
    )
    .unwrap()
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Lookup,
    AnonymousClaim,
    AuthenticatedClaim,
}
async fn run(fault: Fault) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let cfg = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    let secret = "synthetic-isolated-host-secret-32-bytes";
    let status = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &cfg),
        BootstrapOwner {
            email: "owner@example.test",
            name: "Owner",
            password: PASSWORD,
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let tenant = status.tenant_id.unwrap();
    let org = status.organization_id.unwrap();
    let handles = open_ready(&root).await.unwrap();
    // Create an existing non-member through the same BetterAuth identity using
    // the trusted bootstrap-only builder; sign-in below is real Host HTTP.
    let trusted = build_auth_with_policy(
        pharos_server_host::auth_config(secret.into(), &cfg),
        &handles.identity,
        SignupPolicy::BootstrapOnly,
    )
    .await
    .unwrap();
    let signup = trusted
        .call_endpoint(
            HttpMethod::Post,
            "/sign-up/email",
            EndpointInput {
                body: Some(
                    json!({"email":"existing@example.test","name":"Existing","password":PASSWORD}),
                ),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let signup_body = signup.body.json().unwrap().unwrap();
    let existing = signup_body["user"]["id"].as_str().unwrap().to_owned();
    let app = pharos_server_host::router(root.clone(), web, secret.into(), cfg)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = ServerGuard(Some(tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop_rx.await;
            })
            .await;
    })));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let owner_cookie = cookie(&client, &base, "owner@example.test").await;
    let existing_cookie = cookie(&client, &base, "existing@example.test").await;
    let lookup_token = invite(
        &client,
        &base,
        &tenant,
        &owner_cookie,
        "missing@example.test",
    )
    .await;
    let anon_token = invite(&client, &base, &tenant, &owner_cookie, "anon@example.test").await;
    let auth_token = invite(
        &client,
        &base,
        &tenant,
        &owner_cookie,
        "existing@example.test",
    )
    .await;
    let path = root.join("invitations.sqlite");
    let mut observed = None;
    let mut recovery_ok = false;
    let mut pre_fault_ok = true;
    if fault == Fault::Lookup {
        let held = RestoreFile::remove_for_fixture(&path);
        observed = Some(observe(accept(&client, &base, &lookup_token, None).await).await);
        held.restore();
        let store = InvitationStore::open(&path).unwrap();
        pre_fault_ok = store
            .lookup(&lookup_token)
            .map(|item| item.status == "pending")
            .unwrap_or(false);
        let response = accept(&client, &base, &lookup_token, None).await;
        recovery_ok = response.status() == 200
            && accepted_member(
                &handles,
                &store,
                &lookup_token,
                "missing@example.test",
                &org,
            )
            .await;
    }
    let store = InvitationStore::open(&path).unwrap();
    for (token, email, actor_cookie) in [
        (&anon_token, "anon@example.test", None),
        (
            &auth_token,
            "existing@example.test",
            Some(existing_cookie.as_str()),
        ),
    ] {
        if (actor_cookie.is_none() && fault != Fault::AnonymousClaim)
            || (actor_cookie.is_some() && fault != Fault::AuthenticatedClaim)
        {
            continue;
        }
        let lock = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        // Reads remain possible under a reserved writer lock. The holder is
        // dropped (and SQLite rolls back) even on an unexpected early return.
        let readable = store
            .lookup(token)
            .map(|item| item.status == "pending")
            .unwrap_or(false);
        let start = Instant::now();
        observed = Some(observe(accept(&client, &base, token, actor_cookie).await).await);
        let waited = start.elapsed() >= Duration::from_secs(4);
        let still_pending = pending(&lock, email);
        let no_effect = if actor_cookie.is_none() {
            matches!(handles.identity.user_id_for_email(email).await, Ok(None))
        } else {
            matches!(
                handles.identity.memberships().role(&existing, &org).await,
                Ok(None)
            )
        };
        lock.execute_batch("ROLLBACK").unwrap();
        pre_fault_ok = readable && waited && still_pending && no_effect;
        let response = accept(&client, &base, token, actor_cookie).await;
        recovery_ok =
            response.status() == 200 && accepted_member(&handles, &store, token, email, &org).await;
    }
    let _ = stop.send(());
    let mut join = server.0.take().unwrap();
    let server_drained = match tokio::time::timeout(Duration::from_secs(5), &mut join).await {
        Ok(result) => result.is_ok(),
        Err(_) => {
            join.abort();
            let _ = join.await;
            false
        }
    };
    // Assertions deliberately follow file restoration, lock release, recovery,
    // and server drain: the current implementation produces a safe red result.
    let observed = observed.expect("fixture did not execute a fault");
    assert!(
        pre_fault_ok && recovery_ok && server_drained,
        "fixture recovery or server drain failed"
    );
    assert!(
        observed.status == 503
            && observed.no_store
            && observed.body_complete
            && observed.code == "unavailable",
        "unexpected safe response: {observed:?}"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lookup_outage_returns_unavailable() {
    tokio::time::timeout(Duration::from_secs(50), run(Fault::Lookup))
        .await
        .expect("bounded fixture deadline");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn anonymous_claim_lock_returns_unavailable() {
    tokio::time::timeout(Duration::from_secs(50), run(Fault::AnonymousClaim))
        .await
        .expect("bounded fixture deadline");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authenticated_claim_lock_returns_unavailable() {
    tokio::time::timeout(Duration::from_secs(50), run(Fault::AuthenticatedClaim))
        .await
        .expect("bounded fixture deadline");
}
