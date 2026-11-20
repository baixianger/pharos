//! Durable at-most-once guard, not a Session registry or execution queue.
//! A committed pending receipt survives a crash between external effect and result.
use crate::host_session::HostSessionFault;
use pharos_protocol::host_session::{HostSessionActionRequest, HostSessionActionResponse};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Mutex, time::Duration};

pub(crate) type ActionOutcome = Result<HostSessionActionResponse, HostSessionFault>;
pub(crate) enum ReceiptClaim {
    Fresh,
    Replayed(Box<ActionOutcome>),
}
pub(crate) struct ActionReceipts {
    connection: Mutex<Connection>,
}
fn storage_error(error: impl std::fmt::Display) -> HostSessionFault {
    HostSessionFault::Internal(format!(
        "durable action receipt storage unavailable: {error}"
    ))
}
pub(crate) fn unknown_outcome() -> HostSessionFault {
    HostSessionFault::Internal("remote action outcome is unknown; inspect owner history before retrying; this idempotency key will not execute again".into())
}
fn fingerprint(request: &HostSessionActionRequest) -> Result<Vec<u8>, HostSessionFault> {
    // Correlation actionId changes on retry. Typed payload, owner and canonical
    // Session define the effect; no plaintext request is retained in this ledger.
    let bytes = serde_json::to_vec(&(
        &request.host_device_id,
        &request.session_id,
        &request.action,
    ))
    .map_err(storage_error)?;
    Ok(Sha256::digest(bytes).to_vec())
}
impl ActionReceipts {
    pub(crate) fn open(directory: &Path) -> Result<Self, HostSessionFault> {
        let path = directory.join("action-receipts.sqlite3");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => file.sync_all().map_err(storage_error)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage_error(error)),
        }
        let metadata = std::fs::symlink_metadata(&path).map_err(storage_error)?;
        if !metadata.file_type().is_file() {
            return Err(storage_error("receipt path must be a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(storage_error("receipt file must be private (0600)"));
            }
        }
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(storage_error)?;
        Self::initialize(connection)
    }
    #[cfg(test)]
    pub(crate) fn memory() -> Result<Self, HostSessionFault> {
        Self::initialize(Connection::open_in_memory().map_err(storage_error)?)
    }
    fn initialize(mut connection: Connection) -> Result<Self, HostSessionFault> {
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(storage_error)?;
        // EXTRA makes DELETE-journal commits durable, including the directory
        // unlink. Fullfsync requests the stronger macOS synchronization primitive.
        connection
            .execute_batch("PRAGMA synchronous=EXTRA; PRAGMA fullfsync=ON;")
            .map_err(storage_error)?;
        let journal: String = connection
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(storage_error)?;
        if journal != "delete" && connection.path().is_some_and(|path| !path.is_empty()) {
            return Err(storage_error(
                "receipt journal must use DELETE mode; refusing implicit migration",
            ));
        }
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(storage_error)?;
        match version {
            0 => {
                let tables: i64 = tx.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'", [], |r| r.get(0)).map_err(storage_error)?;
                if tables != 0 {
                    return Err(storage_error(
                        "unrecognized receipt schema; refusing repair",
                    ));
                }
                tx.execute_batch("CREATE TABLE action_receipts (
                    peer_endpoint TEXT NOT NULL,
                    idempotency_key TEXT NOT NULL,
                    fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
                    state TEXT NOT NULL CHECK(state IN ('pending','completed')),
                    outcome_json TEXT,
                    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                    completed_at INTEGER,
                    PRIMARY KEY(peer_endpoint,idempotency_key),
                    CHECK((state='pending' AND outcome_json IS NULL AND completed_at IS NULL)
                       OR (state='completed' AND outcome_json IS NOT NULL AND completed_at IS NOT NULL))
                ); PRAGMA user_version=1;").map_err(storage_error)?;
            }
            1 => {}
            _ => return Err(storage_error("unsupported receipt schema; refusing repair")),
        }
        tx.commit().map_err(storage_error)?;
        // Verify required columns even when an existing DB claims version1.
        connection.prepare("SELECT peer_endpoint,idempotency_key,fingerprint,state,outcome_json,created_at,completed_at FROM action_receipts LIMIT 0").map_err(storage_error)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }
    pub(crate) fn claim(
        &self,
        peer: &str,
        request: &HostSessionActionRequest,
    ) -> Result<ReceiptClaim, HostSessionFault> {
        let fingerprint = fingerprint(request)?;
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| storage_error("receipt connection poisoned"))?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let row: Option<(Vec<u8>,String,Option<String>)> = tx.query_row(
            "SELECT fingerprint,state,outcome_json FROM action_receipts WHERE peer_endpoint=?1 AND idempotency_key=?2",
            params![peer, request.idempotency_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        ).optional().map_err(storage_error)?;
        if let Some((stored, state, outcome)) = row {
            if stored != fingerprint {
                return Err(HostSessionFault::InvalidRequest(
                    "idempotencyKey reused with a different host session action".into(),
                ));
            }
            if state != "completed" {
                return Err(unknown_outcome());
            }
            let outcome = serde_json::from_str(
                &outcome.ok_or_else(|| storage_error("missing receipt outcome"))?,
            )
            .map_err(storage_error)?;
            return Ok(ReceiptClaim::Replayed(Box::new(outcome)));
        }
        tx.execute("INSERT INTO action_receipts(peer_endpoint,idempotency_key,fingerprint,state) VALUES(?1,?2,?3,'pending')",
            params![peer, request.idempotency_key, fingerprint]).map_err(storage_error)?;
        tx.commit().map_err(storage_error)?;
        Ok(ReceiptClaim::Fresh)
    }
    pub(crate) fn complete(
        &self,
        peer: &str,
        request: &HostSessionActionRequest,
        outcome: &ActionOutcome,
    ) -> Result<(), HostSessionFault> {
        let json = serde_json::to_string(outcome).map_err(|_| unknown_outcome())?;
        let connection = self.connection.lock().map_err(|_| unknown_outcome())?;
        let changed = connection.execute("UPDATE action_receipts SET state='completed',outcome_json=?1,completed_at=unixepoch() WHERE peer_endpoint=?2 AND idempotency_key=?3 AND fingerprint=?4 AND state='pending'",
            params![json,peer,request.idempotency_key,fingerprint(request)?]).map_err(|_| unknown_outcome())?;
        if changed != 1 {
            return Err(unknown_outcome());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_session::ActionDispatcher;
    use pharos_protocol::host_session::HostSessionActionPayload;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn request(key: &str, text: &str) -> HostSessionActionRequest {
        HostSessionActionRequest::new(
            "correlation-1",
            "owner",
            "native-session",
            key,
            HostSessionActionPayload::SendMessage {
                text: text.into(),
                request_id: None,
            },
        )
    }
    fn response(r: &HostSessionActionRequest) -> HostSessionActionResponse {
        HostSessionActionResponse::new(&r.action_id, &r.host_device_id, &r.session_id)
    }
    #[test]
    fn frozen_v1_receipts_remain_readable_after_protocol_and_provider_upgrades() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/action-receipts-v1.json"))
                .unwrap();
        assert_eq!(fixture["formatVersion"], 1);
        let hex = fixture["fingerprintHex"].as_str().unwrap();
        let digest: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        let mut request: HostSessionActionRequest =
            serde_json::from_value(fixture["request"].clone()).unwrap();
        // New v2 callers must still recover the completed v1 receipt/result.
        request.payload_version = pharos_protocol::host_session::ACTION_VERSION;
        request.validate().unwrap();
        assert_eq!(
            fingerprint(&request).unwrap(),
            digest,
            "effect format changed; preserve old receipts through an explicit migration"
        );
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = ActionDispatcher::open(dir.path(), 8).unwrap();
        let connection = Connection::open(dir.path().join("action-receipts.sqlite3")).unwrap();
        for row in fixture["rows"].as_array().unwrap() {
            request.idempotency_key = row["key"].as_str().unwrap().into();
            connection.execute("INSERT INTO action_receipts(peer_endpoint,idempotency_key,fingerprint,state,outcome_json,completed_at) VALUES('peer',?1,?2,'completed',?3,unixepoch())",params![request.idempotency_key,digest,serde_json::to_string(&row["outcome"]).unwrap()]).unwrap();
            let result = dispatcher.execute("peer", request.clone(), |_| {
                panic!("frozen receipt invoked provider")
            });
            if row["outcome"].get("Ok").is_some() {
                let response = result.unwrap();
                assert_eq!(response.session_id, "native-session");
                assert_eq!(response.action_id, "new-correlation");
            } else {
                assert_eq!(
                    result,
                    Err(HostSessionFault::Unsupported(
                        "fixture provider cannot stop".into()
                    ))
                );
            }
        }
    }
    #[test]
    fn durable_storage_configuration_is_observed_on_the_writer_connection() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = ActionReceipts::open(dir.path()).unwrap();
        let connection = receipts.connection.lock().unwrap();
        let sync: i64 = connection
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        let fullfsync: i64 = connection
            .query_row("PRAGMA fullfsync", [], |r| r.get(0))
            .unwrap();
        let journal: String = connection
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        let version: String = connection
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            sync, 3,
            "receipts need durable commit before external effects"
        );
        assert_eq!(fullfsync, 1);
        assert_eq!(journal, "delete");
        eprintln!(
            "receipt writer: SQLite={version}; synchronous={sync}; fullfsync={fullfsync}; journal={journal}"
        );
    }
    #[test]
    fn a_result_for_another_owner_never_becomes_a_completed_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = ActionDispatcher::open(dir.path(), 8).unwrap();
        let error = dispatcher
            .execute("peer", request("key", "effect"), |r| {
                let mut wrong = response(r);
                wrong.session_id = "another-session".into();
                Ok(wrong)
            })
            .unwrap_err();
        assert!(error.message().contains("outcome is unknown"));
        drop(dispatcher);
        let reopened = ActionDispatcher::open(dir.path(), 8).unwrap();
        assert!(
            reopened
                .execute("peer", request("key", "effect"), |_| panic!(
                    "mismatched result was reexecuted"
                ))
                .unwrap_err()
                .message()
                .contains("outcome is unknown")
        );
    }
    #[test]
    fn completed_actions_survive_reopen_capacity_and_new_correlation() {
        let dir = tempfile::tempdir().unwrap();
        let calls = AtomicUsize::new(0);
        {
            let dispatcher = ActionDispatcher::open(dir.path(), 1).unwrap();
            for key in ["original", "later-1", "later-2"] {
                dispatcher
                    .execute("peer-a", request(key, "original effect"), |r| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(response(r))
                    })
                    .unwrap();
            }
        }
        let dispatcher = ActionDispatcher::open(dir.path(), 1).unwrap();
        let mut retry = request("original", "original effect");
        retry.action_id = "new-correlation".into();
        let replay = dispatcher
            .execute("peer-a", retry.clone(), |_| {
                panic!("durable replay executed again")
            })
            .unwrap();
        assert_eq!(replay.action_id, retry.action_id);
        assert_eq!(replay.session_id, "native-session");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(matches!(
            dispatcher.execute("peer-a", request("original", "changed effect"), |_| panic!(
                "conflict executed"
            )),
            Err(HostSessionFault::InvalidRequest(_))
        ));
        dispatcher
            .execute("peer-b", retry, |r| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(response(r))
            })
            .unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            4,
            "receipts must be scoped by authenticated peer"
        );
        let connection = Connection::open(dir.path().join("action-receipts.sqlite3")).unwrap();
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM action_receipts WHERE state='completed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 4);
        let digest: Vec<u8> = connection
            .query_row("SELECT fingerprint FROM action_receipts LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(digest.len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(dir.path().join("action-receipts.sqlite3"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[test]
    fn known_rejection_is_replayed_but_provider_failure_stays_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = ActionDispatcher::open(dir.path(), 8).unwrap();
        let rejection = HostSessionFault::Unsupported("provider cannot revive".into());
        assert_eq!(
            dispatcher.execute("peer", request("unsupported", "effect"), |_| Err(
                rejection.clone()
            )),
            Err(rejection.clone())
        );
        let unknown = dispatcher
            .execute("peer", request("uncertain", "effect"), |_| {
                Err(HostSessionFault::AdapterUnavailable(
                    "provider stream ended".into(),
                ))
            })
            .unwrap_err();
        assert!(unknown.message().contains("outcome is unknown"));
        drop(dispatcher);
        let reopened = ActionDispatcher::open(dir.path(), 8).unwrap();
        assert_eq!(
            reopened.execute("peer", request("unsupported", "effect"), |_| panic!(
                "known rejection executed again"
            )),
            Err(rejection)
        );
        let retry = reopened
            .execute("peer", request("uncertain", "effect"), |_| {
                panic!("uncertain provider executed again")
            })
            .unwrap_err();
        assert!(retry.message().contains("outcome is unknown"));
    }
    #[test]
    fn storage_failure_after_effect_preserves_pending_and_refuses_replay() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = ActionDispatcher::open(dir.path(), 8).unwrap();
        let error=dispatcher.execute("peer",request("key","effect"),|r| {
            let connection=Connection::open(dir.path().join("action-receipts.sqlite3")).unwrap();
            connection.execute_batch("CREATE TRIGGER reject_completion BEFORE UPDATE ON action_receipts BEGIN SELECT RAISE(ABORT,'injected result storage failure'); END;").unwrap();
            Ok(response(r))
        }).unwrap_err();
        assert!(error.message().contains("outcome is unknown"));
        drop(dispatcher);
        let reopened = ActionDispatcher::open(dir.path(), 8).unwrap();
        assert!(
            reopened
                .execute("peer", request("key", "effect"), |_| panic!(
                    "effect executed after failed result commit"
                ))
                .unwrap_err()
                .message()
                .contains("outcome is unknown")
        );
    }
    #[test]
    fn a_separate_connection_cannot_execute_an_inflight_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let first = ActionDispatcher::open(dir.path(), 8).unwrap();
        let second = ActionDispatcher::open(dir.path(), 8).unwrap();
        first
            .execute("peer", request("key", "effect"), |r| {
                let error = second
                    .execute("peer", request("key", "effect"), |_| {
                        panic!("second connection executed pending action")
                    })
                    .unwrap_err();
                assert!(error.message().contains("outcome is unknown"));
                second
                    .execute("peer", request("other", "answer"), |r| Ok(response(r)))
                    .unwrap();
                Ok(response(r))
            })
            .unwrap();
        second
            .execute("peer", request("key", "effect"), |_| {
                panic!("completed action was repeated")
            })
            .unwrap();
    }
    #[test]
    fn future_or_unrecognized_receipt_schema_fails_without_repair() {
        for sql in [
            "PRAGMA user_version=99;",
            "CREATE TABLE unrelated(value TEXT);",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("action-receipts.sqlite3");
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            drop(options.open(&file).unwrap());
            let connection = Connection::open(&file).unwrap();
            connection.execute_batch(sql).unwrap();
            drop(connection);
            let before = std::fs::read(&file).unwrap();
            assert!(ActionDispatcher::open(dir.path(), 8).is_err());
            assert_eq!(std::fs::read(&file).unwrap(), before);
        }
    }
    #[test]
    fn abrupt_exit_after_effect_is_not_reexecuted_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "action_receipts::tests::crash_after_effect_child",
                "--ignored",
                "--nocapture",
            ])
            .env("PHAROS_RECEIPT_CRASH_DIR", dir.path())
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(74),
            "owned child did not reach the injected crash: {}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert_eq!(
            std::fs::read(dir.path().join("effect.marker")).unwrap(),
            b"performed once"
        );
        let dispatcher = ActionDispatcher::open(dir.path(), 8).unwrap();
        assert!(
            dispatcher
                .execute("peer", request("crashed", "effect"), |_| panic!(
                    "crashed action executed again"
                ))
                .unwrap_err()
                .message()
                .contains("outcome is unknown")
        );
        let connection = Connection::open(dir.path().join("action-receipts.sqlite3")).unwrap();
        let (state, outcome): (String, Option<String>) = connection
            .query_row("SELECT state,outcome_json FROM action_receipts", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(state, "pending");
        assert!(outcome.is_none());
        assert_eq!(
            connection
                .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
    #[test]
    #[ignore = "owned child process used only by abrupt-exit parent test"]
    fn crash_after_effect_child() {
        let directory =
            std::env::var_os("PHAROS_RECEIPT_CRASH_DIR").expect("owned crash directory required");
        let dir = Path::new(&directory);
        let dispatcher = ActionDispatcher::open(dir, 8).unwrap();
        let _ = dispatcher.execute("peer", request("crashed", "effect"), |_| {
            use std::io::Write;
            let mut marker = std::fs::File::create(dir.join("effect.marker")).unwrap();
            marker.write_all(b"performed once").unwrap();
            marker.sync_all().unwrap();
            std::process::exit(74)
        });
        panic!("injected process exit did not happen");
    }
}
