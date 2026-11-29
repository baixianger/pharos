//! One synchronous libtest owns the runtime and the single supervisor task.
use std::future::Future;
async fn supervise<F: Future + Send + 'static>(body: F) -> Result<F::Output, ()>
where
    F::Output: Send + 'static,
{
    let owner = tokio::spawn(body);
    // No timeout discards the handle. An external process interruption remains
    // the responsibility of the outer owned-process supervisor.
    owner.await.map_err(|_| ())
}
fn owned_runtime<F: Future + Send + 'static>(body: F) -> Result<F::Output, ()>
where
    F::Output: Send + 'static,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|_| ())?;
    let result = runtime.block_on(supervise(body));
    drop(runtime);
    result
}
pub(super) fn run<F: Future + Send + 'static>(body: F) -> Result<F::Output, ()>
where
    F::Output: Send + 'static,
{
    let baseline = super::receipt_trace::supervisor_trace_baseline();
    let result = owned_runtime(body)?;
    if !super::receipt_trace::check_after_shutdown(baseline) {
        return Err(());
    }
    Ok(result)
}
#[test]
fn abandoned_caller_does_not_detach_owner() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let terminal = Arc::new(AtomicBool::new(false));
    let observed = terminal.clone();
    owned_runtime(async move {
        let (release, barrier) = tokio::sync::oneshot::channel();
        let (receipt, caller) = tokio::sync::oneshot::channel::<()>();
        drop(caller);
        let waiter = tokio::spawn(async move {
            let _ = barrier.await;
            let _ = receipt.send(());
            observed.store(true, Ordering::SeqCst);
        });
        let _ = release.send(());
        waiter.await.unwrap();
    })
    .unwrap();
    assert!(terminal.load(Ordering::SeqCst));
}
