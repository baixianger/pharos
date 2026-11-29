//! Exclusive lifetime lease for one configured worker on a single data root.
use std::{
    fs::OpenOptions,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
pub(crate) struct WorkerLease(std::fs::File);
impl WorkerLease {
    pub(crate) fn acquire(root: &Path) -> Result<Self, &'static str> {
        let path = root.join(".configured-worker.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
            .map_err(|_| "configured worker lock unavailable")?;
        let meta = file
            .metadata()
            .map_err(|_| "configured worker lock unavailable")?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
        {
            return Err("invalid configured worker lock");
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("configured worker already running");
        }
        let current =
            std::fs::symlink_metadata(&path).map_err(|_| "configured worker lock unavailable")?;
        if !current.is_file() || current.dev() != meta.dev() || current.ino() != meta.ino() {
            return Err("invalid configured worker lock");
        }
        Ok(Self(file))
    }
}
impl Drop for WorkerLease {
    fn drop(&mut self) {
        let _ = &self.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn aborted_outer_task_keeps_lock_until_blocking_operation_finishes() {
        let root = tempfile::tempdir().unwrap();
        let lease = std::sync::Arc::new(WorkerLease::acquire(root.path()).unwrap());
        let worker_lease = lease.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let outer = tokio::spawn(async move {
            let blocking_lease = worker_lease.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _lease = blocking_lease;
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                drop(_lease);
                done_tx.send(()).unwrap();
            })
            .await;
        });
        tokio::task::spawn_blocking(move || {
            started_rx.recv_timeout(std::time::Duration::from_secs(5))
        })
        .await
        .unwrap()
        .unwrap();
        outer.abort();
        let _ = outer.await;
        drop(lease);
        let child = |path: &Path| {
            std::process::Command::new("python3")
            .args(["-c", "import fcntl,sys; f=open(sys.argv[1], 'r+');\ntry: fcntl.flock(f, fcntl.LOCK_EX|fcntl.LOCK_NB)\nexcept BlockingIOError: sys.exit(17)"])
            .arg(path.join(".configured-worker.lock")).status().unwrap()
        };
        assert_eq!(child(root.path()).code(), Some(17));
        release_tx.send(()).unwrap();
        tokio::task::spawn_blocking(move || {
            done_rx.recv_timeout(std::time::Duration::from_secs(5))
        })
        .await
        .unwrap()
        .unwrap();
        assert!(child(root.path()).success());
    }

    #[test]
    fn only_one_worker_owns_root_and_symlink_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let first = WorkerLease::acquire(root.path()).unwrap();
        assert!(WorkerLease::acquire(root.path()).is_err());
        let child = |path: &Path| {
            std::process::Command::new("python3")
            .args(["-c", "import fcntl,sys; f=open(sys.argv[1], 'r+');\ntry: fcntl.flock(f, fcntl.LOCK_EX|fcntl.LOCK_NB)\nexcept BlockingIOError: sys.exit(17)"])
            .arg(path.join(".configured-worker.lock")).status().unwrap()
        };
        assert_eq!(child(root.path()).code(), Some(17));
        drop(first);
        assert!(child(root.path()).success());
        let next = WorkerLease::acquire(root.path()).unwrap();
        drop(next);
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            root.path().join(".configured-worker.lock"),
            other.path().join(".configured-worker.lock"),
        )
        .unwrap();
        assert!(WorkerLease::acquire(other.path()).is_err());
    }
}
