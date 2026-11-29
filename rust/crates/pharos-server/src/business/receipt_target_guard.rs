//! Test-only owned fixture target: no connection is opened by this helper.
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
pub(crate) struct Target {
    file: std::fs::File,
    path: PathBuf,
    dev: u64,
    ino: u64,
    nonce: String,
    original: [u8; 32],
    app_digest: [u8; 32],
    migration_digest: [u8; 32],
}
impl Target {
    pub(super) fn open(app: &str, migration: &str) -> Result<Self, ()> {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_FIXTURE_TARGET").ok_or(())?);
        Self::open_path(path, app, migration)
    }
    fn open_path(path: PathBuf, app: &str, migration: &str) -> Result<Self, ()> {
        if !path.is_absolute() {
            return Err(());
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|_| ())?;
        let fd = file.metadata().map_err(|_| ())?;
        let entry = std::fs::symlink_metadata(&path).map_err(|_| ())?;
        if !fd.is_file()
            || !entry.is_file()
            || fd.uid() != unsafe { libc::geteuid() }
            || entry.uid() != fd.uid()
            || fd.permissions().mode() & 0o7777 != 0o600
            || entry.permissions().mode() & 0o7777 != 0o600
            || fd.nlink() != 1
            || entry.nlink() != 1
            || (fd.dev(), fd.ino()) != (entry.dev(), entry.ino())
            || fd.len() > 65536
        {
            return Err(());
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if bytes.len() > 65536 {
            return Err(());
        }
        let target: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
        let t = target.as_object().ok_or(())?;
        if t.len() != 7
            || t.get("host").and_then(|x| x.as_str()) != Some("127.0.0.1")
            || t.get("port").and_then(|x| x.as_u64()) != Some(25439)
            || t.get("database").and_then(|x| x.as_str()) != Some("pharos_identity_test")
            || t.get("owner_role").and_then(|x| x.as_str()) != Some("pharos_identity_migrator")
            || t.get("app_role").and_then(|x| x.as_str()) != Some("pharos_identity_app")
        {
            return Err(());
        }
        let nonce = t
            .get("identity_nonce")
            .and_then(|x| x.as_str())
            .filter(|x| !x.is_empty() && x.len() < 256)
            .ok_or(())?
            .to_owned();
        let container = t
            .get("container_id")
            .and_then(|x| x.as_str())
            .filter(|x| x.len() == 64 && x.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(())?;
        if container.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(());
        }
        for (raw, role) in [
            (app, "pharos_identity_app"),
            (migration, "pharos_identity_migrator"),
        ] {
            let u = url::Url::parse(raw).map_err(|_| ())?;
            if !matches!(u.scheme(), "postgres" | "postgresql")
                || u.host_str() != Some("127.0.0.1")
                || u.port() != Some(25439)
                || u.path() != "/pharos_identity_test"
                || u.username() != role
                || u.password().is_none_or(str::is_empty)
                || u.fragment().is_some()
                || u.query().is_some()
            {
                return Err(());
            }
        }
        let result = Self {
            file,
            path,
            dev: fd.dev(),
            ino: fd.ino(),
            nonce,
            original: {
                use sha2::Digest;
                sha2::Sha256::digest(&bytes).into()
            },
            app_digest: {
                use sha2::Digest;
                sha2::Sha256::digest(app.as_bytes()).into()
            },
            migration_digest: {
                use sha2::Digest;
                sha2::Sha256::digest(migration.as_bytes()).into()
            },
        };
        result.check()?;
        Ok(result)
    }
    pub(crate) fn check(&self) -> Result<(), ()> {
        let fd = self.file.metadata().map_err(|_| ())?;
        let entry = std::fs::symlink_metadata(&self.path).map_err(|_| ())?;
        if !fd.is_file()
            || !entry.is_file()
            || fd.uid() != unsafe { libc::geteuid() }
            || entry.uid() != fd.uid()
            || fd.permissions().mode() & 0o7777 != 0o600
            || entry.permissions().mode() & 0o7777 != 0o600
            || fd.nlink() != 1
            || entry.nlink() != 1
            || (fd.dev(), fd.ino()) != (self.dev, self.ino)
            || (entry.dev(), entry.ino()) != (self.dev, self.ino)
        {
            return Err(());
        }
        use sha2::Digest;
        use std::os::unix::fs::FileExt;
        let mut bytes = vec![0; 65537];
        let mut offset = 0usize;
        while offset < bytes.len() {
            let n = self
                .file
                .read_at(&mut bytes[offset..], offset as u64)
                .map_err(|_| ())?;
            if n == 0 {
                break;
            }
            offset += n;
        }
        if offset > 65536 {
            return Err(());
        }
        bytes.truncate(offset);
        let actual: [u8; 32] = sha2::Sha256::digest(&bytes).into();
        let after = self.file.metadata().map_err(|_| ())?;
        let path_after = std::fs::symlink_metadata(&self.path).map_err(|_| ())?;
        if actual != self.original
            || (
                after.dev(),
                after.ino(),
                after.len(),
                after.mtime(),
                after.mtime_nsec(),
            ) != (fd.dev(), fd.ino(), fd.len(), fd.mtime(), fd.mtime_nsec())
            || (path_after.dev(), path_after.ino()) != (self.dev, self.ino)
        {
            return Err(());
        }
        Ok(())
    }
    pub(crate) fn nonce(&self) -> &str {
        &self.nonce
    }
    pub(crate) fn matches_app(&self, app:&str)->bool {
        use sha2::Digest;
        <[u8;32]>::from(sha2::Sha256::digest(app.as_bytes())) == self.app_digest
    }
    pub(crate) fn matches_migration(&self, migration:&str)->bool {
        use sha2::Digest;
        <[u8;32]>::from(sha2::Sha256::digest(migration.as_bytes())) == self.migration_digest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn target_rejects_wrong_role_port_content_and_replacement() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("target.json");
        let value = serde_json::json!({"host":"127.0.0.1","port":25439,"database":"pharos_identity_test","owner_role":"pharos_identity_migrator","app_role":"pharos_identity_app","identity_nonce":"synthetic-nonce","container_id":"a".repeat(64)});
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let app = "postgres://pharos_identity_app:p@127.0.0.1:25439/pharos_identity_test";
        let owner = "postgres://pharos_identity_migrator:p@127.0.0.1:25439/pharos_identity_test";
        assert!(Target::open_path(
            path.clone(),
            app,
            "postgres://wrong:p@127.0.0.1:25439/pharos_identity_test"
        )
        .is_err());
        assert!(Target::open_path(
            path.clone(),
            "postgres://pharos_identity_app:p@127.0.0.1:25440/pharos_identity_test",
            owner
        )
        .is_err());
        let target = Target::open_path(path.clone(), app, owner).unwrap();
        assert_eq!(target.nonce(), "synthetic-nonce");
        std::fs::write(&path, b"changed").unwrap();
        assert!(target.check().is_err());
        drop(target);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let target = Target::open_path(path.clone(), app, owner).unwrap();
        let replacement = dir.path().join("replacement");
        std::fs::write(&replacement, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert!(target.check().is_err());
    }
}
