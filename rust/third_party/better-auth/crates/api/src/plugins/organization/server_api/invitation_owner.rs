//! Source-only draft: own transactional invitation tasks beyond request waiters.
use super::native::PreparedTransactionalInvitation;
use better_auth_core::{AuthSchema, store::InvitationTransactionError, store::BoxedTransactionValue};
use futures_util::FutureExt;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use tokio::{runtime::Handle, sync::{oneshot, watch}, task::JoinHandle};

type ResultValue = Result<BoxedTransactionValue, InvitationTransactionError>;
struct State {
    tasks: Vec<JoinHandle<()>>,
    closing: Option<watch::Receiver<Option<bool>>>,
}
pub struct InvitationTaskOwner { runtime: Handle, state: Mutex<State>, panicked: Arc<AtomicBool> }
pub struct InvitationTaskReceipt { result: oneshot::Receiver<ResultValue> }
#[derive(Clone)]
pub struct InvitationDrainReceipt { result: watch::Receiver<Option<bool>> }
impl InvitationTaskOwner {
    pub fn new() -> Result<Self, InvitationTransactionError> {
        let runtime = Handle::try_current().map_err(|_| InvitationTransactionError::Unsupported)?;
        Ok(Self { runtime, state: Mutex::new(State { tasks: Vec::new(), closing: None }), panicked: Arc::new(AtomicBool::new(false)) })
    }
    pub fn start<S: AuthSchema>(&self, prepared: PreparedTransactionalInvitation<S>)
        -> Result<InvitationTaskReceipt, InvitationTransactionError> {
        self.spawn_owned(async move { prepared.commit().await.map(|value| Box::new(value) as BoxedTransactionValue) })
    }
    /// Trusted in-process Host work only. It grants no raw database access;
    /// lifecycle ownership persists if the request waiter is cancelled.
    pub fn start_trusted<F>(&self, future: F) -> Result<InvitationTaskReceipt, InvitationTransactionError>
    where F: std::future::Future<Output = ResultValue> + Send + 'static {
        self.spawn_owned(future)
    }
    fn spawn_owned<F>(&self, future: F) -> Result<InvitationTaskReceipt, InvitationTransactionError>
    where F: std::future::Future<Output = ResultValue> + Send + 'static {
        let mut state = self.state.lock().map_err(|_| InvitationTransactionError::Unsupported)?;
        if state.closing.is_some() { return Err(InvitationTransactionError::Unsupported); }
        // Observe completed handles before releasing them; retain any whose
        // completion cannot be observed immediately, even if is_finished said yes.
        let mut pending = Vec::new();
        for mut task in std::mem::take(&mut state.tasks) {
            if task.is_finished() {
                match (&mut task).now_or_never() {
                    Some(Ok(())) => continue,
                    Some(Err(_)) => { self.panicked.store(true, Ordering::Release); continue; }
                    None => {}
                }
            }
            pending.push(task);
        }
        state.tasks = pending;
        if state.tasks.len() >= 128 { return Err(InvitationTransactionError::Unsupported); }
        let panicked = self.panicked.clone();
        let (sender, result) = oneshot::channel();
        let task = self.runtime.spawn(async move {
            let value = match std::panic::AssertUnwindSafe(future).catch_unwind().await {
                Ok(value) => value,
                Err(_) => { panicked.store(true, Ordering::Release); Err(InvitationTransactionError::UnknownCommit) }
            };
            let _ = sender.send(value);
        });
        state.tasks.push(task);
        Ok(InvitationTaskReceipt { result })
    }
    /// Close admission once. Every caller receives the same shared completion.
    pub fn begin_shutdown(&self) -> Result<InvitationDrainReceipt, InvitationTransactionError> {
        let mut state = self.state.lock().map_err(|_| InvitationTransactionError::Unsupported)?;
        if let Some(result) = &state.closing { return Ok(InvitationDrainReceipt { result: result.clone() }); }
        let tasks = std::mem::take(&mut state.tasks);
        let (sender, result) = watch::channel(None);
        state.closing = Some(result.clone());
        let panicked = self.panicked.clone();
        self.runtime.spawn(async move {
            let mut complete = true;
            for task in tasks { if task.await.is_err() { complete = false; } }
            complete &= !panicked.load(Ordering::Acquire);
            sender.send_replace(Some(complete));
        });
        Ok(InvitationDrainReceipt { result })
    }
}
impl InvitationTaskReceipt {
    pub async fn wait(self) -> ResultValue { self.result.await.unwrap_or(Err(InvitationTransactionError::UnknownCommit)) }
}
impl InvitationDrainReceipt {
    pub async fn wait(mut self) -> bool {
        loop {
            if let Some(complete) = *self.result.borrow_and_update() { return complete; }
            if self.result.changed().await.is_err() { return false; }
        }
    }
}
impl Drop for InvitationTaskOwner {
    fn drop(&mut self) {
        let state = match self.state.get_mut() { Ok(state) => state, Err(poisoned) => poisoned.into_inner() };
        let tasks = std::mem::take(&mut state.tasks);
        self.runtime.spawn(async move { for task in tasks { let _ = task.await; } });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_waiters_leave_owned_task_and_late_drain_waits() {
        let owner = InvitationTaskOwner::new().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let receipt = owner.spawn_owned(async move {
            let _ = started_tx.send(()); let _ = release_rx.await;
            Err(InvitationTransactionError::Unsupported)
        }).unwrap();
        started_rx.await.unwrap(); drop(receipt);
        let first = owner.begin_shutdown().unwrap();
        let mut wait = Box::pin(first.wait());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut wait).await.is_err());
        drop(wait);
        let second = owner.begin_shutdown().unwrap();
        let mut wait = Box::pin(second.wait());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut wait).await.is_err());
        assert!(owner.spawn_owned(async { Err(InvitationTransactionError::Unsupported) }).is_err());
        release_tx.send(()).unwrap(); assert!(wait.await);
        assert!(owner.begin_shutdown().unwrap().wait().await);
    }
    #[tokio::test]
    async fn panic_does_not_skip_joining_another_live_task() {
        let owner = InvitationTaskOwner::new().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let live = owner.spawn_owned(async move {
            let _ = started_tx.send(()); let _ = release_rx.await;
            Err(InvitationTransactionError::Unsupported)
        }).unwrap();
        started_rx.await.unwrap();
        let failed = owner.spawn_owned(async { panic!("fixed synthetic panic") }).unwrap();
        assert!(matches!(failed.wait().await, Err(InvitationTransactionError::UnknownCommit)));
        let mut drain = Box::pin(owner.begin_shutdown().unwrap().wait());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut drain).await.is_err());
        release_tx.send(()).unwrap(); let _ = live.wait().await;
        assert!(!drain.await);
    }
    #[tokio::test]
    async fn panic_is_observed_even_after_completed_task_reaping() {
        let owner = InvitationTaskOwner::new().unwrap();
        let receipt = owner.spawn_owned(async { panic!("fixed synthetic panic") }).unwrap();
        assert!(matches!(receipt.wait().await, Err(InvitationTransactionError::UnknownCommit)));
        let second = owner.spawn_owned(async { Err(InvitationTransactionError::Unsupported) }).unwrap();
        let _ = second.wait().await;
        assert!(!owner.begin_shutdown().unwrap().wait().await);
    }
}
