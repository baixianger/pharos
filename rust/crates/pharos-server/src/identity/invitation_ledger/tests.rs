use super::*;
use std::{os::unix::fs::PermissionsExt, sync::mpsc};

#[tokio::test]
async fn local_lifecycle_and_unavailable() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = InvitationStore::initialize(root.path().join("invites.sqlite")).unwrap();
    let lease = Arc::new(crate::maintenance::HostLease::acquire(root.path()).unwrap());
    let ledger = InvitationLedger::from_local(store, lease);
    let (item, token) = ledger
        .create("tenant-a", "org-a", "a@example.test", "member", "fixture")
        .await
        .unwrap();
    assert_eq!(ledger.lookup(&token).await.unwrap().id, item.id);
    assert!(ledger.list("tenant-b").await.unwrap().is_empty());
    assert_eq!(ledger.claim(&token).await.unwrap().status, "processing");
    assert!(matches!(
        ledger.claim(&token).await,
        Err(InvitationError::Conflict)
    ));
    ledger.finish(&item.id).await.unwrap();
    assert!(matches!(
        ledger.finish(&item.id).await,
        Err(InvitationError::Conflict)
    ));
    assert!(matches!(
        ledger.revoke("tenant-b", &item.id).await,
        Err(InvitationError::Denied)
    ));
    let (pending, pending_token) = ledger
        .create(
            "tenant-a",
            "org-a",
            "b@example.test",
            "member",
            "fixture-revoke",
        )
        .await
        .unwrap();
    ledger.revoke("tenant-a", &pending.id).await.unwrap();
    assert_eq!(
        ledger.lookup(&pending_token).await.unwrap().status,
        "revoked"
    );
    assert!(
        ledger
            .list("tenant-a")
            .await
            .unwrap()
            .iter()
            .any(|row| row.id == pending.id && row.status == "revoked")
    );
    assert!(matches!(
        ledger.claim(&pending_token).await,
        Err(InvitationError::Conflict)
    ));
    std::fs::remove_file(root.path().join("invites.sqlite")).unwrap();
    assert!(matches!(
        ledger.list("tenant-a").await,
        Err(InvitationError::Unavailable)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_does_not_block_executor_and_timeout_is_unknown() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let lease = Arc::new(crate::maintenance::HostLease::acquire(root.path()).unwrap());
    let held = lease.clone();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let (cancel_watch_tx, cancel_watch_rx) = mpsc::sync_channel::<()>(1);
    let rescue = release_tx.clone();
    let fired = Arc::new(AtomicBool::new(false));
    let watchdog_fired = fired.clone();
    // The watchdog is an OS thread, so it releases even if a regression blocks
    // the only Tokio executor thread. Always join it before assertions.
    let watchdog = std::thread::spawn(move || {
        if cancel_watch_rx
            .recv_timeout(Duration::from_secs(2))
            .is_err()
        {
            watchdog_fired.store(true, Ordering::SeqCst);
            let _ = rescue.try_send(());
        }
    });
    let task = tokio::spawn(blocking(Duration::from_millis(100), move || {
        let _held = held;
        entered_tx
            .send(())
            .map_err(|_| InvitationError::Unavailable)?;
        release_rx
            .recv()
            .map_err(|_| InvitationError::Unavailable)?;
        done_tx.send(()).map_err(|_| InvitationError::Unavailable)?;
        Ok(())
    }));
    let entered = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if entered_rx.try_recv().is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    let timed_out = matches!(task.await, Ok(Err(InvitationError::Unavailable)));
    drop(lease);
    let locked_while_running =
        crate::maintenance::ExclusiveMaintenanceLease::acquire(root.path()).is_err();
    let _ = release_tx.try_send(());
    let done = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if done_rx.try_recv().is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    let unlocked_after = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if crate::maintenance::ExclusiveMaintenanceLease::acquire(root.path()).is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    let _ = cancel_watch_tx.try_send(());
    let watchdog_joined = watchdog.join().is_ok();
    assert!(
        entered
            && timed_out
            && locked_while_running
            && done
            && unlocked_after
            && watchdog_joined
            && !fired.load(Ordering::SeqCst),
        "blocking executor, timeout, or lease regression"
    );
}
