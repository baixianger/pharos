//! Private staged offline coordinator. This module is not yet integrated.
use super::held_source::{HeldSource, HoldError};
use super::held_target::HeldRestoreTarget;
use super::restore_compare::compare_restored;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CoordinatorError {
    Invalid,
    Unavailable,
    DuplicateMembers,
    Cancelled,
    UnknownCommit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProcessStatus {
    Running,
    CleanupUnknown,
    Completed,
    Failed,
}

/// Owns the held source transaction and direct child together. `poll` never
/// releases either while cleanup is unknown. On accidental owner drop, a
/// reaper thread retains the transaction until that exact child terminates;
/// process/runtime death still relies on PostgreSQL session cleanup.
#[must_use]
pub(super) struct MigrationCoordinator {
    source: Option<HeldSource>,
    target: Option<HeldRestoreTarget>,
    terminal_status: Option<ProcessStatus>,
    child: Option<Child>,
    input: Option<ChildStdin>,
    challenge: i64,
    handshake_complete: bool,
    response: PathBuf,
    deadline: Instant,
    timed_out: bool,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl MigrationCoordinator {
    /// `request` is built exclusively by the private owned-target lifecycle:
    /// source/restore connection parameters contain pgpass paths, not passwords;
    /// the exported snapshot is overwritten from the held source itself.
    pub(super) fn start(
        source: HeldSource,
        target: HeldRestoreTarget,
        private_dir: &Path,
        mut request: serde_json::Value,
    ) -> Result<Self, (CoordinatorError, HeldSource, HeldRestoreTarget)> {
        let challenge = i64::from_ne_bytes(
            uuid::Uuid::new_v4().as_bytes()[..8]
                .try_into()
                .expect("uuid width"),
        );
        let setup = (|| {
            use std::os::unix::fs::MetadataExt;
            let meta =
                std::fs::symlink_metadata(private_dir).map_err(|_| CoordinatorError::Invalid)?;
            if !private_dir.is_absolute()
                || !meta.is_dir()
                || meta.file_type().is_symlink()
                || meta.uid() != unsafe { libc::geteuid() }
                || meta.permissions().mode() & 0o777 != 0o700
            {
                return Err(CoordinatorError::Invalid);
            }
            let object = request.as_object_mut().ok_or(CoordinatorError::Invalid)?;
            if object.len() != 5
                || !object.contains_key("source")
                || !object.contains_key("restore")
                || !object.contains_key("archive")
                || !object.contains_key("snapshot")
                || !object.contains_key("postgresBinDir")
            {
                return Err(CoordinatorError::Invalid);
            }
            object.insert("targetChallenge".into(), serde_json::Value::from(challenge));
            object.insert(
                "snapshot".into(),
                serde_json::Value::String(source.snapshot.clone()),
            );
            let input = serde_json::to_vec(&request).map_err(|_| CoordinatorError::Invalid)?;
            if input.len() > 65536 {
                return Err(CoordinatorError::Invalid);
            }
            let path = private_dir.join("backup-process-response.json");
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| CoordinatorError::Unavailable)?;
            let child = Command::new("/usr/bin/python3")
                .arg("-I")
                .arg("-c")
                .arg(include_str!("backup_restore.py"))
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/opt/homebrew/bin")
                .env(
                    "HOME",
                    std::env::var_os("HOME").ok_or(CoordinatorError::Invalid)?,
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::from(file))
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| CoordinatorError::Unavailable)?;
            Ok((child, path, input))
        })();
        let (mut child, path, input) = match setup {
            Ok(v) => v,
            Err(e) => return Err((e, source, target)),
        };
        // If stdin fails, keep child/source in the coordinator until its actual
        // terminal status is observed; the transaction must not be lost here.
        let mut child_input = child.stdin.take();
        let sent = child_input.as_mut().is_some_and(|pipe| {
            pipe.write_all(&input)
                .and_then(|_| pipe.write_all(b"\n"))
                .and_then(|_| pipe.flush())
                .is_ok()
        });
        if !sent {
            child_input.take();
        }
        Ok(Self {
            source: Some(source),
            target: Some(target),
            terminal_status: None,
            child: Some(child),
            input: child_input,
            challenge,
            handshake_complete: false,
            response: path,
            deadline: Instant::now() + Duration::from_secs(660),
            timed_out: !sent,
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }
    pub(super) fn cancellation_handle(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.cancelled.clone()
    }
    pub(super) async fn poll(&mut self) -> ProcessStatus {
        if self.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            self.timed_out = true;
            self.input.take();
            if self.terminal_status == Some(ProcessStatus::Completed) {
                self.terminal_status = Some(ProcessStatus::Failed);
            }
        }
        if !self.handshake_complete && !self.timed_out {
            let mut bytes = Vec::new();
            if File::open(&self.response)
                .and_then(|f| f.take(1025).read_to_end(&mut bytes))
                .is_err()
                || bytes.len() > 1024
            {
                self.timed_out = true;
                self.input.take();
            } else if bytes.starts_with(b"{\"status\":\"targetLockHeld\",\"postgresMajor\":18}\n") {
                let valid = match self.target.as_ref() {
                    Some(target) => target.confirm_process_lock(self.challenge).await.is_ok(),
                    None => false,
                };
                let sent = valid
                    && self.input.as_mut().is_some_and(|pipe| {
                        pipe.write_all(b"go\n").and_then(|_| pipe.flush()).is_ok()
                    });
                if sent {
                    self.handshake_complete = true;
                } else {
                    self.timed_out = true;
                }
                self.input.take();
            }
        }
        let child = match self.child.as_mut() {
            Some(child) => child,
            None => return self.terminal_status.unwrap_or(ProcessStatus::Failed),
        };
        let state = match child.try_wait() {
            Ok(Some(status)) => {
                self.child.take();
                let terminal = (|| {
                    if self.timed_out || !status.success() {
                        return ProcessStatus::Failed;
                    }
                    let mut bytes = Vec::new();
                    if File::open(&self.response)
                        .and_then(|f| f.take(1025).read_to_end(&mut bytes))
                        .is_err()
                        || bytes.len() > 1024
                    {
                        return ProcessStatus::Failed;
                    }
                    let mut lines = bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty());
                    if !self.handshake_complete
                        || lines.next()
                            != Some(
                                b"{\"status\":\"targetLockHeld\",\"postgresMajor\":18}".as_slice(),
                            )
                    {
                        return ProcessStatus::Failed;
                    }
                    let result_line = match lines.next() {
                        Some(v) if lines.next().is_none() => v,
                        _ => return ProcessStatus::Failed,
                    };
                    let value: serde_json::Value = match serde_json::from_slice(result_line) {
                        Ok(v) => v,
                        Err(_) => return ProcessStatus::Failed,
                    };
                    let object = match value.as_object() {
                        Some(v) => v,
                        None => return ProcessStatus::Failed,
                    };
                    let sha = object
                        .get("archiveSha256")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let valid = object.len() == 3
                        && object.get("status").and_then(|v| v.as_str()) == Some("restored")
                        && object
                            .get("archiveSize")
                            .and_then(|v| v.as_u64())
                            .is_some_and(|v| v > 0 && v <= 10_737_418_240)
                        && sha.len() == 64
                        && sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                    if valid {
                        ProcessStatus::Completed
                    } else {
                        ProcessStatus::Failed
                    }
                })();
                terminal
            }
            Ok(None) => {
                if Instant::now() >= self.deadline {
                    self.timed_out = true;
                    ProcessStatus::CleanupUnknown
                } else {
                    ProcessStatus::Running
                }
            }
            Err(_) => {
                self.timed_out = true;
                ProcessStatus::CleanupUnknown
            }
        };
        if matches!(state, ProcessStatus::Completed | ProcessStatus::Failed) {
            self.terminal_status = Some(state);
        }
        state
    }
    /// Never consumes or drops leases while the child is still in flight.
    /// The caller owns the isolated target and must exclude other writers/DDL.
    pub(super) async fn finalize(&mut self) -> Result<(), CoordinatorError> {
        let state = self.poll().await;
        if matches!(
            state,
            ProcessStatus::Running | ProcessStatus::CleanupUnknown
        ) {
            return Err(CoordinatorError::Unavailable);
        }
        let mut target = self.target.take().ok_or(CoordinatorError::Invalid)?;
        let source = self.source.take().ok_or(CoordinatorError::Invalid)?;
        let verified = if state == ProcessStatus::Completed {
            match target.validate_after_restore(&source.nonce).await {
                Ok(()) => match target.transaction() {
                    Ok(target_tx) => {
                        compare_restored(source.transaction(), target_tx, &source.nonce)
                            .await
                            .is_ok()
                    }
                    Err(_) => false,
                },
                Err(_) => false,
            }
        } else {
            false
        };
        let target_closed = target.close().await.is_ok();
        if !verified || !target_closed {
            let _ = source.abort().await;
            return Err(CoordinatorError::Unavailable);
        }
        source
            .commit_verified(&self.cancelled)
            .await
            .map_err(Into::into)
    }
}
impl Drop for MigrationCoordinator {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            self.input.take();
            let source = self.source.take();
            let target = self.target.take();
            std::thread::spawn(move || {
                let _ = child.wait();
                drop(target);
                drop(source);
            });
        }
    }
}
impl From<HoldError> for CoordinatorError {
    fn from(e: HoldError) -> Self {
        match e {
            HoldError::Invalid => Self::Invalid,
            HoldError::DuplicateMembers => Self::DuplicateMembers,
            HoldError::Cancelled => Self::Cancelled,
            HoldError::UnknownCommit => Self::UnknownCommit,
            HoldError::Unavailable => Self::Unavailable,
        }
    }
}
