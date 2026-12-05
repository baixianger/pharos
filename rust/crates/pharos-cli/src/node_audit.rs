//! Node-local append-only audit log (ADR-0009 item 4).
//!
//! The Node records every authorization decision it makes about an operation the
//! Server dispatched, in its own file that the Server cannot write. If the
//! Server's record and this one disagree, that is the signal worth investigating.
//!
//! One JSON object per line: `ts_ms`, `actor`, `capability`, `subject`,
//! `decision` (`allowed` or `denied`) and `reason`. The file is opened append-only
//! with mode 0600; an existing file that is a symlink, not a regular file, or
//! readable by group or others is refused (checked on the path, then again on the
//! opened file, which is opened with `O_NOFOLLOW`). Each record is one `write`
//! followed by `sync_data`. If a write fails midway a partial line may remain, so
//! readers must skip lines that are not valid JSON. Callers must not put secrets
//! in `actor`, `subject` or `reason`.
//!
//! Hash chaining and Server-side reconciliation are deliberately deferred
//! (ADR-0009, "推迟" table). Not wired into the Node worker yet.

use std::fmt;
use std::fs::File;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    Denied,
}

impl Decision {
    fn as_str(self) -> &'static str {
        match self {
            Decision::Allowed => "allowed",
            Decision::Denied => "denied",
        }
    }
}

pub struct AuditEvent<'a> {
    pub actor: &'a str,
    pub capability: &'a str,
    pub subject: &'a str,
    pub decision: Decision,
    pub reason: Option<&'a str>,
}

#[derive(Debug)]
pub enum AuditError {
    BadPath,
    Poisoned,
    Io(std::io::Error),
}

impl fmt::Display for AuditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuditError::BadPath => f.write_str("audit log path is not a private regular file"),
            AuditError::Poisoned => f.write_str("audit log lock poisoned"),
            AuditError::Io(error) => write!(f, "audit log I/O failed: {error}"),
        }
    }
}

impl std::error::Error for AuditError {}

pub struct AuditLog {
    file: Mutex<File>,
}

impl AuditLog {
    /// `path` must be absolute. A missing file is created 0600.
    pub fn open(path: &Path) -> Result<Self, AuditError> {
        if !path.is_absolute() {
            return Err(AuditError::BadPath);
        }
        #[cfg(unix)]
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
                    return Err(AuditError::BadPath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(AuditError::Io(error)),
        }
        // O_NOFOLLOW closes the gap between the check above and this open: if the
        // path is swapped for a symlink in between, the open fails with ELOOP.
        #[cfg(unix)]
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|error| {
                if error.raw_os_error() == Some(libc::ELOOP) {
                    AuditError::BadPath
                } else {
                    AuditError::Io(error)
                }
            })?;
        // Re-check the file we actually opened, not the path.
        #[cfg(unix)]
        let meta = file.metadata().map_err(AuditError::Io)?;
        #[cfg(unix)]
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err(AuditError::BadPath);
        }
        #[cfg(unix)]
        pharos_platform::verify_private_file(&file).map_err(|_| AuditError::BadPath)?;
        #[cfg(windows)]
        let file = pharos_platform::open_private_append(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::PermissionDenied
                || error.kind() == std::io::ErrorKind::InvalidInput
            {
                AuditError::BadPath
            } else {
                AuditError::Io(error)
            }
        })?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }

    pub fn record(&self, event: &AuditEvent<'_>) -> Result<(), AuditError> {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut line = serde_json::json!({
            "ts_ms": ts_ms,
            "actor": event.actor,
            "capability": event.capability,
            "subject": event.subject,
            "decision": event.decision.as_str(),
            "reason": event.reason,
        })
        .to_string();
        line.push('\n');
        let mut file = self.file.lock().map_err(|_| AuditError::Poisoned)?;
        file.write_all(line.as_bytes()).map_err(AuditError::Io)?;
        file.sync_data().map_err(AuditError::Io)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn event<'a>(decision: Decision, reason: Option<&'a str>) -> AuditEvent<'a> {
        AuditEvent {
            actor: "server-op-1",
            capability: "fs.browse",
            subject: "/work/proj",
            decision,
            reason,
        }
    }

    #[test]
    fn records_are_json_lines_and_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        {
            let log = AuditLog::open(&path).unwrap();
            log.record(&event(Decision::Allowed, None)).unwrap();
            log.record(&event(Decision::Denied, Some("outside roots")))
                .unwrap();
        }
        AuditLog::open(&path)
            .unwrap()
            .record(&event(Decision::Allowed, None))
            .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["decision"], "allowed");
        assert!(lines[0]["reason"].is_null());
        assert_eq!(lines[1]["decision"], "denied");
        assert_eq!(lines[1]["reason"], "outside roots");
        assert_eq!(lines[2]["capability"], "fs.browse");
        assert!(lines[0]["ts_ms"].as_u64().unwrap() > 0);
    }

    #[cfg(unix)]
    #[test]
    fn new_log_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        AuditLog::open(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_paths_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            AuditLog::open(Path::new("relative.jsonl")),
            Err(AuditError::BadPath)
        ));
        let target = dir.path().join("target");
        fs::write(&target, b"").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(AuditLog::open(&link), Err(AuditError::BadPath)));
        let loose = dir.path().join("loose.jsonl");
        fs::write(&loose, b"").unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(AuditLog::open(&loose), Err(AuditError::BadPath)));
        assert!(matches!(
            AuditLog::open(dir.path()),
            Err(AuditError::BadPath)
        ));
        for (name, mode) in [
            ("gwrite.jsonl", 0o620),
            ("gread.jsonl", 0o640),
            ("wread.jsonl", 0o604),
        ] {
            let p = dir.path().join(name);
            fs::write(&p, b"").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
            assert!(
                matches!(AuditLog::open(&p), Err(AuditError::BadPath)),
                "accepted {name}"
            );
        }
    }

    #[test]
    fn rejects_hardlinked_audit_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        drop(AuditLog::open(&path).unwrap());
        std::fs::hard_link(&path, dir.path().join("alias")).unwrap();
        assert!(AuditLog::open(&path).is_err());
    }

    #[test]
    fn append_only_preserves_prefix_and_escapes_newlines_without_extra_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        {
            let log = AuditLog::open(&path).unwrap();
            log.record(&event(Decision::Allowed, None)).unwrap();
        }
        let first_snapshot = fs::read(&path).unwrap();
        {
            let log = AuditLog::open(&path).unwrap();
            log.record(&AuditEvent {
                actor: "actor\nforged",
                capability: "session.chat",
                subject: "/work/\"quoted\"\r\npath",
                decision: Decision::Denied,
                reason: Some("line1\n{\"decision\":\"allowed\"}"),
            })
            .unwrap();
        }
        let after = fs::read(&path).unwrap();
        assert!(after.starts_with(&first_snapshot));
        let text = String::from_utf8(after).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let parsed: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        let obj = parsed.as_object().unwrap();
        assert_eq!(obj.len(), 6);
        assert_eq!(obj["actor"], "actor\nforged");
        assert_eq!(obj["subject"], "/work/\"quoted\"\r\npath");
        assert_eq!(obj["decision"], "denied");
        assert_eq!(obj["reason"], "line1\n{\"decision\":\"allowed\"}");
    }
}
