//! Private service liveness receipt, refreshed only by authenticated Server heartbeats.
use std::{fs::{self, OpenOptions}, io::Write, os::unix::fs::{MetadataExt, OpenOptionsExt}, path::Path, time::{SystemTime, UNIX_EPOCH}};

pub(super) struct Status<'a>(Option<&'a Path>);
impl<'a> Status<'a> {
    pub fn new(path: Option<&'a Path>) -> Result<Self, String> {
        if let Some(path) = path {
            let parent = fs::symlink_metadata(path.parent().ok_or("invalid status path")?).map_err(|_| "status parent unavailable")?;
            if !parent.is_dir() || parent.uid() != unsafe { libc::geteuid() } || parent.mode() & 0o077 != 0 { return Err("status parent must be a private directory".into()); }
            if let Ok(m) = fs::symlink_metadata(path) {
                if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 { return Err("unsafe status file".into()); }
                fs::remove_file(path).map_err(|_| "cannot reset connection status")?;
            }
        }
        Ok(Self(path))
    }
    pub fn heartbeat(&self, interval_ms: u64) -> Result<(), String> {
        let Some(path) = self.0 else { return Ok(()) };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| "invalid clock")?.as_secs();
        let temp = path.with_extension(format!("{}-{}.tmp", std::process::id(), now));
        let result = (|| {
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&temp).map_err(|_| "cannot create connection status")?;
            let value = serde_json::json!({"pid":std::process::id(),"heartbeatAt":now,"expiresAt":now + interval_ms.clamp(1_000,300_000)/1000 + 15});
            f.write_all(value.to_string().as_bytes()).map_err(|_| "cannot write connection status")?;
            fs::rename(&temp,path).map_err(|_| "cannot publish connection status")
        })();
        if result.is_err() { let _ = fs::remove_file(temp); }
        Ok(result?)
    }
}
impl Drop for Status<'_> { fn drop(&mut self) { if let Some(path) = self.0 { let _ = fs::remove_file(path); } } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn receipt_is_private_removed_on_disconnect_and_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap(); fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700)).unwrap();
        let path=dir.path().join("connection.json");
        { let status=Status::new(Some(&path)).unwrap();status.heartbeat(45_000).unwrap();
          let value:serde_json::Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
          assert_eq!(value["pid"],std::process::id()); assert!(value["expiresAt"].as_u64().unwrap()>value["heartbeatAt"].as_u64().unwrap());
          assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777,0o600);
        }
        assert!(!path.exists());
        let target=dir.path().join("keep");fs::write(&target,b"keep").unwrap();std::os::unix::fs::symlink(&target,&path).unwrap();
        assert!(Status::new(Some(&path)).is_err());assert_eq!(fs::read(target).unwrap(),b"keep");
    }
}
