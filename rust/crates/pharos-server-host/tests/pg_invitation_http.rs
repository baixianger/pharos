//! Disposable PG + real BetterAuth HTTP integration; no production Host.
use axum::http::StatusCode;
use better_auth::{integrations::axum::AxumIntegration, AuthConfig};
use pharos_server::identity::{PgIdentityStore, PgSessionAuthority};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fmt,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tracing::{
    field::{Field, Visit},
    instrument::WithSubscriber,
    span::{Attributes, Id, Record},
    Event, Subscriber,
};
use tracing_subscriber::{
    filter::LevelFilter,
    layer::{Context, SubscriberExt},
    Layer,
};
// Explicit synthetic key reference for this dedicated fixture only.
struct SyntheticKey;
impl pharos_server::ManagedDeliveryKeyResolver for SyntheticKey {
    fn resolve(&self, reference: &str) -> Result<zeroize::Zeroizing<[u8; 32]>, ()> {
        if reference != "fixture-delivery-v1" {
            return Err(());
        }
        Ok(zeroize::Zeroizing::new([37; 32]))
    }
}
struct Findings {
    needles: Vec<String>,
    leak: AtomicBool,
}
struct Detector(Arc<Findings>);
struct Visitor<'a>(&'a Findings);
impl Visit for Visitor<'_> {
    fn record_debug(&mut self, _: &Field, v: &dyn fmt::Debug) {
        let text = format!("{v:?}");
        if text.contains("phi1_")
            || self
                .0
                .needles
                .iter()
                .any(|n| !n.is_empty() && text.contains(n))
        {
            self.0.leak.store(true, Ordering::Relaxed)
        }
    }
}
impl<S: Subscriber> Layer<S> for Detector {
    fn on_new_span(&self, a: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        a.record(&mut Visitor(&self.0))
    }
    fn on_record(&self, _: &Id, r: &Record<'_>, _: Context<'_, S>) {
        r.record(&mut Visitor(&self.0))
    }
    fn on_event(&self, e: &Event<'_>, _: Context<'_, S>) {
        e.record(&mut Visitor(&self.0))
    }
}
fn config(path: &PathBuf) -> Result<Value, ()> {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| ())?;
    let fd = file.metadata().map_err(|_| ())?;
    let pm = std::fs::symlink_metadata(path).map_err(|_| ())?;
    if !path.is_absolute()
        || !fd.is_file()
        || !pm.is_file()
        || fd.uid() != unsafe { libc::geteuid() }
        || fd.permissions().mode() & 0o777 != 0o600
        || fd.dev() != pm.dev()
        || fd.ino() != pm.ino()
        || fd.len() > 65536
    {
        return Err(());
    }
    let mut data = Vec::new();
    Read::by_ref(&mut file)
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|_| ())?;
    if data.len() > 65536 {
        return Err(());
    }
    serde_json::from_slice(&data).map_err(|_| ())
}
#[tokio::test]
#[ignore = "requires dedicated PG identity/control/invitation fixture and safe target binding"]
async fn pg_invitation_http_session_tenant_and_one_use() {
    let path =
        PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
    let cfg = config(&path).map_err(|_| ()).expect("private fixture");
    let get = |k: &str| {
        cfg.get(k)
            .and_then(Value::as_str)
            .expect("fixture field")
            .to_owned()
    };
    let app_url = get("app_url");
    let migration_url = get("migration_url");
    let tenant_a = get("tenant_a");
    let tenant_b = get("tenant_b");
    let a = get("session_a");
    let b = get("session_b");
    let c = get("session_c");
    let mut needles = vec![
        app_url.clone(),
        migration_url.clone(),
        a.clone(),
        b.clone(),
        c.clone(),
        "synthetic-fixture-secret-0123456789abcdef".into(),
    ];
    for raw in [&app_url, &migration_url] {
        let u = url::Url::parse(raw).map_err(|_| ()).expect("fixture url");
        let p = u
            .password()
            .filter(|p| !p.is_empty())
            .expect("fixture password");
        needles.push(p.to_owned());
        let q = format!("p={}", p.replace('+', "%2B"));
        needles.push(
            url::form_urlencoded::parse(q.as_bytes())
                .next()
                .expect("password")
                .1
                .into_owned(),
        );
    }
    let found = Arc::new(Findings {
        needles,
        leak: AtomicBool::new(false),
    });
    let dispatch = tracing::Dispatch::new(
        tracing_subscriber::registry()
            .with(Detector(found.clone()))
            .with(LevelFilter::TRACE),
    );
    tracing::dispatcher::set_global_default(dispatch.clone())
        .map_err(|_| ())
        .expect("isolated trace");
    let result: Result<(), &str> = async {
        let pg = PgIdentityStore::open(&app_url)
            .await
            .map_err(|_| "identity")?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| "listener")?;
        let origin = format!("http://{}", listener.local_addr().map_err(|_| "listener")?);
        let auth_config = || {
            AuthConfig::new("synthetic-fixture-secret-0123456789abcdef")
                .base_url(origin.clone())
                .base_path("/auth")
                .trusted_origins(vec![origin.clone()])
        };
        let authority = PgSessionAuthority::new(auth_config(), &pg)
            .await
            .map_err(|_| "authority")?;
        let auth = authority.auth();
        let invite = pharos_server_host::pg_invitations::router(
            authority,
            auth_config(),
            HashSet::from([origin.clone()]),
            pharos_server::ManagedDeliveryConfig {
                active_version: "v1".into(),
                versions: vec![pharos_server::ManagedKeyVersion {
                    version_id: "v1".into(),
                    reference: "fixture-delivery-v1".into(),
                }],
            },
            &SyntheticKey,
        )
        .await
        .map_err(|_| "router")?;
        let router = axum::Router::new()
            .nest("/auth", auth.clone().axum_router())
            .with_state(auth)
            .merge(invite);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|_| "client")?;
        let (stop, recv) = tokio::sync::oneshot::channel::<()>();
        let child_dispatch = dispatch.clone();
        let mut server = tokio::spawn(
            async move {
                axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        let _ = recv.await;
                    })
                    .await
            }
            .with_subscriber(child_dispatch),
        );
        let tested: Result<(), &str> = async {
            let url = format!("{origin}/api/v1/tenants/{tenant_a}/invitations");
            let send = |token: &str, email: &str| {
                client
                    .post(&url)
                    .header("origin", &origin)
                    .header("idempotency-key", "same-op")
                    .bearer_auth(token)
                    .json(&json!({"email":email,"role":"member"}))
            };
            let before: Value = client
                .get(&url)
                .bearer_auth(&a)
                .send()
                .await
                .map_err(|_| "list")?
                .json()
                .await
                .map_err(|_| "list")?;
            let nonowner = send(&c, "denied@fixture.invalid")
                .send()
                .await
                .map_err(|_| "request")?;
            if nonowner.status() != StatusCode::FORBIDDEN {
                return Err("member authority");
            }
            let foreign = client
                .post(format!("{origin}/api/v1/tenants/{tenant_b}/invitations"))
                .header("origin", &origin)
                .bearer_auth(&a)
                .header("idempotency-key", "foreign-op")
                .json(&json!({"email":"denied@fixture.invalid","role":"member"}))
                .send()
                .await
                .map_err(|_| "request")?;
            if foreign.status() != StatusCode::FORBIDDEN {
                return Err("tenant authority");
            }
            let after: Value = client
                .get(&url)
                .bearer_auth(&a)
                .send()
                .await
                .map_err(|_| "list")?
                .json()
                .await
                .map_err(|_| "list")?;
            if before != after {
                return Err("denied effects");
            }
            // Two requests race on the same operation.  The second may see
            // the unknown fence while the winning dispatch is in flight.
            let (first, second) = tokio::join!(
                send(&a, "fixture-b@fixture.invalid").send(),
                send(&a, "fixture-b@fixture.invalid").send(),
            );
            let first = first.map_err(|_| "request")?;
            let second = second.map_err(|_| "request")?;
            let statuses = [first.status(), second.status()];
            if !statuses.contains(&StatusCode::OK)
                || statuses
                    .iter()
                    .any(|s| *s != StatusCode::OK && *s != StatusCode::SERVICE_UNAVAILABLE)
            {
                return Err("concurrent operation");
            }
            let first_body: Option<Value> = if first.status() == StatusCode::OK {
                Some(first.json().await.map_err(|_| "body")?)
            } else {
                None
            };
            let second_body: Option<Value> = if second.status() == StatusCode::OK {
                Some(second.json().await.map_err(|_| "body")?)
            } else {
                None
            };
            if let (Some(a), Some(b)) = (&first_body, &second_body) {
                if a["acceptLink"] != b["acceptLink"]
                    || a["invitation"]["expiresAt"] != b["invitation"]["expiresAt"]
                {
                    return Err("concurrent canonical replay");
                }
            }
            let body = first_body.or(second_body).ok_or("invite creation")?;
            // The first response is deliberately treated as lost by the caller;
            // the repeat must recover the exact same link and original expiry.
            let replay = send(&a, "fixture-b@fixture.invalid")
                .send()
                .await
                .map_err(|_| "request")?;
            if replay.status() != StatusCode::OK {
                return Err("lost acknowledgement");
            }
            let repeated: Value = replay.json().await.map_err(|_| "body")?;
            if repeated["acceptLink"] != body["acceptLink"]
                || repeated["invitation"]["expiresAt"] != body["invitation"]["expiresAt"]
            {
                return Err("canonical replay");
            }
            let changed = send(&a, "other@fixture.invalid")
                .send()
                .await
                .map_err(|_| "request")?;
            if changed.status() != StatusCode::CONFLICT {
                return Err("changed request");
            }

            let link = body["acceptLink"].as_str().ok_or("link")?;
            let token = link.split_once("#token=").ok_or("link")?.1;
            let accept = |who: &str| {
                client
                    .post(format!("{origin}/api/v1/invitations/accept"))
                    .header("origin", &origin)
                    .bearer_auth(who)
                    .json(&json!({"token":token}))
            };
            let wrong = accept(&a).send().await.map_err(|_| "request")?;
            if wrong.status() != StatusCode::FORBIDDEN {
                return Err("email mismatch");
            }
            let after_wrong: Value = client
                .get(&url)
                .bearer_auth(&a)
                .send()
                .await
                .map_err(|_| "list")?
                .json()
                .await
                .map_err(|_| "list")?;
            if after_wrong["invitations"]
                .as_array()
                .is_none_or(|v| v.len() != 1 || v[0]["status"] != "pending")
            {
                return Err("mismatch effects");
            }
            let accepted = accept(&b).send().await.map_err(|_| "request")?;
            if accepted.status() != StatusCode::OK {
                return Err("accept");
            }
            let replay = accept(&b).send().await.map_err(|_| "request")?;
            if replay.status() != StatusCode::CONFLICT {
                return Err("one use");
            }
            Ok(())
        }
        .await;
        let _ = stop.send(());
        let stopped = tokio::time::timeout(Duration::from_secs(10), &mut server).await;
        let clean = matches!(stopped, Ok(Ok(Ok(()))));
        if !clean {
            server.abort();
            let _ = server.await;
            return Err("listener cleanup");
        };
        tested
    }
    .with_subscriber(dispatch.clone())
    .await;
    assert!(!found.leak.load(Ordering::Relaxed), "trace guard");
    if let Err(stage) = result {
        panic!("fixed fixture stage failed: {stage}");
    }
}
