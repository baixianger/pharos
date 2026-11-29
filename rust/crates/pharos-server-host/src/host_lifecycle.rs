//! Host shutdown and shared task-drain ownership.
use crate::HostConfig;
use axum::Router;
use std::sync::atomic::Ordering;
use tokio::{net::TcpListener, task::JoinHandle};

type HostError = Box<dyn std::error::Error + Send + Sync>;

fn stop(config: &HostConfig) {
    config.discovery_stop.store(true, Ordering::Release);
    config.native_human_stop.store(true, Ordering::Release);
    #[cfg(feature = "worker")]
    config.worker_cancelled.store(true, Ordering::Release);
}

// Every std mutex guard ends in this synchronous function; none crosses await.
fn take_tasks(config: &HostConfig) -> Vec<JoinHandle<()>> {
    let mut tasks = std::mem::take(&mut *config.native_human_tasks.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some(task) = config.discovery_task.lock().unwrap_or_else(|e| e.into_inner()).take() {
        tasks.push(task);
    }
    #[cfg(feature = "worker")]
    {
        if let Some(task) = config.product_feedback_task.lock().unwrap_or_else(|e| e.into_inner()).take() {
            tasks.push(task);
        }
        tasks.extend(std::mem::take(&mut *config.worker_tasks.lock().unwrap_or_else(|e| e.into_inner())));
    }
    tasks
}

async fn drain(config: &HostConfig) -> bool {
    let tasks = take_tasks(config);
    let mut failed = false;
    for task in tasks { failed |= task.await.is_err(); }
    // Worker registration is closed after all worker tasks have joined. Keep
    // the drain coordinator and config alive until every blocking model call
    // actually reaches terminal; a waiting caller may time out independently.
    #[cfg(feature = "worker")]
    { failed |= config.model_supervisor.drain_all().await.is_err(); }
    let invitations = config.local_invitation_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(invitations) = invitations {
        match invitations.begin_shutdown() {
            Ok(receipt) => failed |= !receipt.wait().await,
            Err(_) => failed = true,
        }
    }
    let backend = config.backend_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(backend) = backend { failed |= backend.begin_close().wait().await.is_err(); }
    failed
}

/// One drain coordinator per HostConfig lifecycle. `HostConfig` stores this
/// Arc<Mutex<DrainState>> and all `from_config` calls reuse that exact Arc.
/// A job is installed under the mutex before any waiter can observe it.
#[derive(Default)]
pub(crate) struct DrainState { running: Option<DrainJob> }
struct DrainJob {
    completion: tokio::sync::watch::Receiver<Option<bool>>,
    // Kept by the shared state until the HostConfig is dropped. Dropping a
    // waiter cannot drop the coordinator task or its owned worker handles.
    _job: JoinHandle<()>,
}

/// Actual production signal, serving, cooperative stop, and all-task drain.
#[derive(Clone)]
pub struct HostLifecycle {
    config: HostConfig,
    state: std::sync::Arc<std::sync::Mutex<DrainState>>,
}
impl HostLifecycle {
    pub fn from_config(config: &HostConfig) -> Self {
        Self { config: config.clone(), state: config.lifecycle_drain_state.clone() }
    }
    /// Serial scope: call only after router() has returned either Ok or Err;
    /// no further task registration may race with this drain. A separately
    /// cancelled construction future is not covered by that guarantee.
    pub async fn cancel_and_wait(&self) -> Result<(), HostError> {
        stop(&self.config);
        let mut completion = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.running.is_none() {
                let (sender, receiver) = tokio::sync::watch::channel(None);
                let config = self.config.clone();
                let job = tokio::spawn(async move {
                    let failed = drain(&config).await;
                    // send_replace records completion even if all current
                    // receivers temporarily disappear between waiters.
                    sender.send_replace(Some(failed));
                });
                state.running = Some(DrainJob { completion: receiver, _job: job });
            }
            state.running.as_ref().unwrap().completion.clone()
        };
        loop {
            let value = *completion.borrow_and_update();
            if let Some(failed) = value {
                return if failed { Err("background worker shutdown failed".into()) } else { Ok(()) };
            }
            // A panicked coordinator closes the channel. Treat as failure,
            // never infer success from the empty registry or closed channel.
            if completion.changed().await.is_err() {
                return Err("background worker shutdown coordinator failed".into());
            }
        }
    }
}

pub async fn serve_host(listener: TcpListener, app: Router, lifecycle: HostLifecycle) -> Result<(), HostError> {
    serve_host_inner(listener, app, lifecycle, std::future::pending::<()>()).await
}

// In-process control for the ignored synthetic fixture only. Production callers
// retain exactly the normal signal path and have no control receiver.
#[cfg(test)]
pub(crate) async fn serve_host_test_control(listener: TcpListener, app: Router, lifecycle: HostLifecycle, control: tokio::sync::oneshot::Receiver<()>) -> Result<(), HostError> {
    serve_host_inner(listener, app, lifecycle, async move { let _ = control.await; }).await
}

async fn serve_host_inner(listener: TcpListener, app: Router, lifecycle: HostLifecycle, control: impl std::future::Future<Output=()> + Send + 'static) -> Result<(), HostError> {
    let config = &lifecycle.config;
    // Register synchronously, before Axum can serve /health. Any setup error
    // stops and drains already-created router workers before returning.
    let signals = (|| -> std::io::Result<_> {
        let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
        Ok((term, interrupt))
    })();
    let (mut term, mut interrupt) = match signals {
        Ok(signals) => signals,
        Err(error) => {
            stop(config);
            drop(app);
            drop(listener);
            if lifecycle.cancel_and_wait().await.is_err() { eprintln!("background worker shutdown failed"); }
            return Err(error.into());
        }
    };
    let signal_config = (*config).clone();
    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => (), _ = interrupt.recv() => (), _ = control => () }
            stop(&signal_config);
        })
        .await;
    lifecycle.cancel_and_wait().await?;
    serve_result.map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::{HostLifecycle, serve_host_test_control};
    use std::sync::atomic::Ordering;
    use tokio::net::TcpListener;
#[cfg(all(test, feature = "worker"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_control_waits_for_worker_drain_and_closes_listener() {
    use super::*;
    use std::time::Duration;
    use tokio::sync::oneshot;
    let cfg=HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
    let (release_tx,release_rx)=oneshot::channel::<()>();
    let stopped=cfg.worker_cancelled.clone();
    cfg.worker_tasks.lock().unwrap().push(tokio::spawn(async move {
        while !stopped.load(Ordering::Acquire) {tokio::task::yield_now().await;}
        release_rx.await.unwrap();
    }));
    let owner=HostLifecycle::from_config(&cfg);
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address=listener.local_addr().unwrap();
    let (stop,control)=oneshot::channel();
    let mut serving=tokio::spawn(serve_host_test_control(listener,Router::new(),owner,control));
    stop.send(()).unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100),&mut serving).await.is_err());
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5),serving).await.unwrap().unwrap().unwrap();
    assert!(TcpListener::bind(address).await.is_ok());
}

#[cfg(all(test, feature = "worker"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_first_waiter_cannot_drop_workers_or_hide_failure() {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    use tokio::sync::oneshot;
    use std::time::Duration;

    let config = HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let observed = finished.clone();
    // Panic first, gated worker second: a failed join must not skip another.
    config.worker_tasks.lock().unwrap().push(tokio::spawn(async { panic!("synthetic worker panic"); }));
    config.worker_tasks.lock().unwrap().push(tokio::spawn(async move {
        entered_tx.send(()).unwrap();
        release_rx.await.unwrap();
        observed.store(true, Ordering::Release);
    }));
    entered_rx.await.unwrap(); // actual registered worker has reached gate
    let first_owner = HostLifecycle::from_config(&config);
    let second_owner = HostLifecycle::from_config(&config); // independently made
    let state = config.lifecycle_drain_state.clone();
    let first = tokio::spawn(async move { first_owner.cancel_and_wait().await });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if state.lock().unwrap().running.is_some() { break; }
        assert!(tokio::time::Instant::now() < deadline, "coordinator not installed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let second = tokio::spawn(async move { second_owner.cancel_and_wait().await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!second.is_finished(), "second waiter returned while registered worker was gated");
    assert!(!finished.load(Ordering::Acquire));
    release_tx.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), second).await.unwrap().unwrap();
    assert!(matches!(result, Err(ref e) if e.to_string() == "background worker shutdown failed"));
    assert!(finished.load(Ordering::Acquire), "worker was not awaited after panic");
    assert!(config.worker_tasks.lock().unwrap().is_empty());
    // A third caller observes the recorded failure, not a false empty success.
    let again = HostLifecycle::from_config(&config).cancel_and_wait().await;
    assert!(matches!(again, Err(ref e) if e.to_string() == "background worker shutdown failed"));
}

#[cfg(feature = "worker")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn real_local_router_backend_and_worker_drain_before_lease_release() {
        use pharos_server::{
            bootstrap::{BootstrapOwner, initialize_new},
            maintenance::ExclusiveMaintenanceLease,
        };
        use std::{os::unix::fs::PermissionsExt, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().join("root");
        let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "synthetic").unwrap();
        let cfg = crate::HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
        let secret = "synthetic-fixture-secret-32-bytes";
        initialize_new(
            &root,
            crate::auth_config(secret.into(), &cfg),
            BootstrapOwner {
                email: "owner@example.test",
                name: "Owner",
                password: "Synthetic-Password-12345!",
                organization_name: "Synthetic",
                organization_slug: "synthetic",
            },
        )
        .await
        .unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        cfg.worker_tasks
            .lock()
            .unwrap()
            .push(tokio::spawn(async move {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }));
        let app = crate::router(root.clone(), web, secret.into(), cfg.clone())
            .await
            .unwrap();
        assert!(cfg.backend_slot.lock().unwrap().is_some());
        entered_rx.await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, control) = tokio::sync::oneshot::channel();
        let lifecycle = HostLifecycle::from_config(&cfg);
        let mut serving = tokio::spawn(serve_host_test_control(listener, app, lifecycle, control));
        // Real mounted router serves the synthetic listener before shutdown.
        let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().unwrap();
        let response = client.get(format!("http://{addr}/health")).header("host", "127.0.0.1:12345").send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        stop.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut serving)
                .await
                .is_err()
        );
        assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(cfg.backend_slot.lock().unwrap().is_none());
        assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
        assert!(TcpListener::bind(addr).await.is_ok());
    }
#[cfg(feature = "worker")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_startup_waiter_drains_spawned_discovery_and_worker_before_releasing_lease() {
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    use pharos_server::{bootstrap::{initialize_new, BootstrapOwner}, maintenance::ExclusiveMaintenanceLease};
    let dir=tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    let root=dir.path().join("root"); let web=dir.path().join("web");
    std::fs::create_dir(&web).unwrap(); std::fs::write(web.join("index.html"),"synthetic").unwrap();
    let mut cfg=crate::HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
    let secret="synthetic-fixture-secret-32-bytes";
    initialize_new(&root,crate::auth_config(secret.into(),&cfg),BootstrapOwner { email:"owner@example.test",name:"Owner",password:"Synthetic-Password-12345!",organization_name:"Synthetic",organization_slug:"synthetic" }).await.unwrap();
    cfg.guest_channels_enabled=true;
    let gate=std::sync::Arc::new(crate::StartupGate { entered: tokio::sync::Notify::new(), release: tokio::sync::Notify::new(), panic_after_release: false });
    cfg.startup_gate=Some(gate.clone());
    let (child_ready_tx,child_ready_rx)=tokio::sync::oneshot::channel();
    let (child_release_tx,child_release_rx)=tokio::sync::oneshot::channel();
    cfg.worker_tasks.lock().unwrap().push(tokio::spawn(async move { let _=child_ready_tx.send(()); let _=child_release_rx.await; }));
    child_ready_rx.await.unwrap();
    let receipt=crate::begin_start(root.clone(),web,secret.into(),cfg.clone()).unwrap();
    let first_receipt=receipt.clone();
    let first=tokio::spawn(async move { first_receipt.wait().await });
    tokio::time::timeout(Duration::from_secs(5),receipt.state.waiter_entered.notified()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30),gate.entered.notified()).await.unwrap();
    assert!(cfg.discovery_task.lock().unwrap().is_some());
    first.abort(); assert!(first.await.unwrap_err().is_cancelled());
    gate.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5),async {
        while !cfg.discovery_stop.load(Ordering::Acquire) { tokio::task::yield_now().await; }
    }).await.unwrap();
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
    let late_receipt=receipt.clone();
    let mut late=tokio::spawn(async move { late_receipt.wait().await });
    tokio::task::yield_now().await;
    assert!(!late.is_finished());
    child_release_tx.send(()).unwrap();
    let result=tokio::time::timeout(Duration::from_secs(10),late).await.unwrap().unwrap();
    assert!(matches!(result, Err("host startup cancelled or failed")));
    assert!(cfg.backend_slot.lock().unwrap().is_none());
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
}

#[cfg(feature = "worker")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn panic_during_startup_drains_registered_children_before_reporting_error() {
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    use pharos_server::{bootstrap::{initialize_new, BootstrapOwner}, maintenance::ExclusiveMaintenanceLease};
    let dir=tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    let root=dir.path().join("root"); let web=dir.path().join("web");
    std::fs::create_dir(&web).unwrap(); std::fs::write(web.join("index.html"),"synthetic").unwrap();
    let mut cfg=crate::HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
    let secret="synthetic-fixture-secret-32-bytes";
    initialize_new(&root,crate::auth_config(secret.into(),&cfg),BootstrapOwner { email:"owner@example.test",name:"Owner",password:"Synthetic-Password-12345!",organization_name:"Synthetic",organization_slug:"synthetic" }).await.unwrap();
    cfg.guest_channels_enabled=true;
    let gate=std::sync::Arc::new(crate::StartupGate { entered: tokio::sync::Notify::new(), release: tokio::sync::Notify::new(), panic_after_release: true });
    cfg.startup_gate=Some(gate.clone());
    let (child_ready_tx,child_ready_rx)=tokio::sync::oneshot::channel();
    let (child_release_tx,child_release_rx)=tokio::sync::oneshot::channel();
    cfg.worker_tasks.lock().unwrap().push(tokio::spawn(async move { let _=child_ready_tx.send(()); let _=child_release_rx.await; }));
    child_ready_rx.await.unwrap();
    let receipt=crate::begin_start(root.clone(),web,secret.into(),cfg.clone()).unwrap();
    let first_receipt=receipt.clone();
    let first=tokio::spawn(async move { first_receipt.wait().await });
    tokio::time::timeout(Duration::from_secs(5),receipt.state.waiter_entered.notified()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30),gate.entered.notified()).await.unwrap();
    assert!(cfg.discovery_task.lock().unwrap().is_some());
    gate.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5),async {
        while !cfg.discovery_stop.load(Ordering::Acquire) { tokio::task::yield_now().await; }
    }).await.unwrap();
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
    assert!(!first.is_finished());
    let late_receipt=receipt.clone();
    let mut late=tokio::spawn(async move { late_receipt.wait().await });
    tokio::task::yield_now().await;
    assert!(!late.is_finished());
    child_release_tx.send(()).unwrap();
    let first_result=tokio::time::timeout(Duration::from_secs(10),first).await.unwrap().unwrap();
    assert!(matches!(first_result, Err("host startup cancelled or failed")));
    let result=tokio::time::timeout(Duration::from_secs(10),late).await.unwrap().unwrap();
    assert!(matches!(result, Err("host startup cancelled or failed")));
    assert!(cfg.backend_slot.lock().unwrap().is_none());
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
}
#[cfg(feature = "worker")]
async fn startup_fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf, crate::HostConfig) {
    use std::os::unix::fs::PermissionsExt;
    use pharos_server::bootstrap::{initialize_new, BootstrapOwner};
    let dir=tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    let root=dir.path().join("root"); let web=dir.path().join("web");
    std::fs::create_dir(&web).unwrap(); std::fs::write(web.join("index.html"),"synthetic").unwrap();
    let mut cfg=crate::HostConfig::local_loopback("http://127.0.0.1:12345").unwrap();
    initialize_new(&root,crate::auth_config("synthetic-fixture-secret-32-bytes".into(),&cfg),BootstrapOwner { email:"owner@example.test",name:"Owner",password:"Synthetic-Password-12345!",organization_name:"Synthetic",organization_slug:"synthetic" }).await.unwrap();
    cfg.guest_channels_enabled=true;
    (dir,root,web,cfg)
}
#[cfg(feature = "worker")]
#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn unpolled_startup_receipts_drop_drains_spawned_tasks() {
    use std::time::Duration;
    use pharos_server::maintenance::ExclusiveMaintenanceLease;
    let (_dir,root,web,mut cfg)=startup_fixture().await;
    let gate=std::sync::Arc::new(crate::StartupGate { entered: tokio::sync::Notify::new(), release: tokio::sync::Notify::new(), panic_after_release:false });
    cfg.startup_gate=Some(gate.clone());
    let receipt=crate::begin_start(root.clone(),web,"synthetic-fixture-secret-32-bytes".into(),cfg.clone()).unwrap();
    let state=receipt.state.clone(); let another=receipt.clone();
    tokio::time::timeout(Duration::from_secs(30),gate.entered.notified()).await.unwrap();
    assert!(cfg.discovery_task.lock().unwrap().is_some());
    drop(receipt); drop(another);
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
    gate.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10),state.terminal.notified()).await.unwrap();
    assert!(cfg.backend_slot.lock().unwrap().is_none());
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
}
#[cfg(feature = "worker")]
#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn overlapping_waiter_abort_cancels_pending_start_for_both() {
    use std::time::Duration;
    use pharos_server::maintenance::ExclusiveMaintenanceLease;
    let (_dir,root,web,mut cfg)=startup_fixture().await;
    let gate=std::sync::Arc::new(crate::StartupGate { entered: tokio::sync::Notify::new(), release: tokio::sync::Notify::new(), panic_after_release:false });
    cfg.startup_gate=Some(gate.clone());
    let receipt=crate::begin_start(root.clone(),web,"synthetic-fixture-secret-32-bytes".into(),cfg.clone()).unwrap();
    let a=receipt.clone(); let b=receipt.clone();
    let first=tokio::spawn(async move { a.wait().await }); let second=tokio::spawn(async move { b.wait().await });
    tokio::time::timeout(Duration::from_secs(5),async { while receipt.state.waiter_count.load(Ordering::Acquire)<2 { tokio::task::yield_now().await; } }).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30),gate.entered.notified()).await.unwrap();
    first.abort(); assert!(first.await.unwrap_err().is_cancelled());
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
    gate.release.notify_one();
    let outcome=tokio::time::timeout(Duration::from_secs(10),second).await.unwrap().unwrap();
    assert!(matches!(outcome,Err("host startup cancelled or failed")));
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
}
#[cfg(feature = "worker")]
#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn cancelled_waiter_waits_for_actual_blocking_lease_preflight() {
    use std::time::Duration;
    use pharos_server::maintenance::ExclusiveMaintenanceLease;
    let (_dir,root,web,mut cfg)=startup_fixture().await;
    let (entered_tx,entered_rx)=tokio::sync::oneshot::channel();
    let gate=std::sync::Arc::new(crate::StartupBlockingGate { entered: std::sync::Mutex::new(Some(entered_tx)), release:(std::sync::Mutex::new(false),std::sync::Condvar::new()) });
    cfg.startup_blocking_gate=Some(gate.clone());
    let receipt=crate::begin_start(root.clone(),web,"synthetic-fixture-secret-32-bytes".into(),cfg.clone()).unwrap();
    let first_receipt=receipt.clone(); let first=tokio::spawn(async move { first_receipt.wait().await });
    tokio::time::timeout(Duration::from_secs(5),receipt.state.waiter_entered.notified()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30),entered_rx).await.unwrap().unwrap();
    first.abort(); assert!(first.await.unwrap_err().is_cancelled());
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_err());
    let late_receipt=receipt.clone(); let late=tokio::spawn(async move { late_receipt.wait().await });
    { let (lock,cv)=&gate.release; *lock.lock().unwrap()=true; cv.notify_one(); }
    let outcome=tokio::time::timeout(Duration::from_secs(30),late).await.unwrap().unwrap();
    assert!(matches!(outcome,Err("host startup cancelled or failed")));
    assert!(ExclusiveMaintenanceLease::acquire(&root).is_ok());
}

}
