//! Synthetic receipt fixture for an already initialized and measured owned database.
#[path = "receipt_identity_fixture.rs"]
mod receipt_identity_fixture;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::Mutex,
};
use tracing::instrument::WithSubscriber;

fn config_digest(
    file: &std::fs::File,
    path: &std::path::Path,
    dev: u64,
    ino: u64,
) -> Result<[u8; 32], ()> {
    use sha2::Digest;
    use std::os::unix::fs::FileExt;
    let m = file.metadata().map_err(|_| ())?;
    let p = std::fs::symlink_metadata(path).map_err(|_| ())?;
    if !m.is_file()
        || !p.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || p.uid() != m.uid()
        || m.permissions().mode() & 0o7777 != 0o600
        || p.permissions().mode() & 0o7777 != 0o600
        || m.nlink() != 1
        || p.nlink() != 1
        || (m.dev(), m.ino()) != (dev, ino)
        || (p.dev(), p.ino()) != (dev, ino)
        || m.len() > 65536
    {
        return Err(());
    }
    let mut bytes = vec![0; 65537];
    let mut off = 0usize;
    while off < bytes.len() {
        let n = file
            .read_at(&mut bytes[off..], off as u64)
            .map_err(|_| ())?;
        if n == 0 {
            break;
        }
        off += n;
    }
    if off > 65536 {
        return Err(());
    }
    bytes.truncate(off);
    let after = file.metadata().map_err(|_| ())?;
    if (
        after.dev(),
        after.ino(),
        after.len(),
        after.mtime(),
        after.mtime_nsec(),
    ) != (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    {
        return Err(());
    }
    Ok(sha2::Sha256::digest(&bytes).into())
}

#[test]
#[ignore = "requires pre-initialized disposable PG18 with measured capabilities"]
fn seed_preinitialized_business_fixture() {
    super::receipt_supervisor::run(seed_inner()).expect("owned supervisor terminal");
}
async fn seed_inner() {
    super::receipt_trace::install().expect("global trace collector");
    let stage = Mutex::new("config");
    let outcome: Result<(), ()> = async {
        let path = PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").ok_or(())?);
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|_| ())?;
        let meta = file.metadata().map_err(|_| ())?;
        if !path.is_absolute()
            || !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.permissions().mode() & 0o777 != 0o600
            || meta.nlink() != 1
            || meta.len() > 65536
        {
            return Err(());
        }
        let input_hash = config_digest(&file, &path, meta.dev(), meta.ino())?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if config_digest(&file, &path, meta.dev(), meta.ino())? != input_hash {
            return Err(());
        }
        let mut v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
        let o = v.as_object().ok_or(())?;
        if o.len() != 2
            || !["migration_url", "app_url"]
                .iter()
                .all(|k| o.contains_key(*k))
        {
            return Err(());
        }
        let migration = v["migration_url"].as_str().ok_or(())?.to_owned();
        let app = v["app_url"].as_str().ok_or(())?.to_owned();
        let target = super::receipt_target_guard::Target::open(&app, &migration)?;
        let mut needles = vec!["synthetic-node-session-secret-012345".to_owned()];
        for raw in [&migration, &app] {
            needles.push(raw.clone());
            let url = url::Url::parse(raw).map_err(|_| ())?;
            let encoded = url.password().filter(|p| !p.is_empty()).ok_or(())?;
            needles.push(encoded.to_owned());
            let q = format!("p={}", encoded.replace('+', "%2B"));
            needles.push(
                url::form_urlencoded::parse(q.as_bytes())
                    .next()
                    .ok_or(())?
                    .1
                    .into_owned(),
            );
        }
        let early_guard = super::receipt_trace::Guard::new(needles.clone());
        let initial: Result<_, ()> = async {
            *stage.lock().unwrap_or_else(|e| e.into_inner()) = "identity_open";
            let identity = crate::identity::PgIdentityStore::open(&app)
                .await
                .map_err(|_| ())?;
            if crate::control::initializer::checked_identity(&identity)
                .await
                .map_err(|_| ())?
                .3
                != target.nonce()
            {
                return Err(());
            }
            target.check()?;
            *stage.lock().unwrap_or_else(|e| e.into_inner()) = "measured_catalog_verify";
            crate::business::verify_measured_components(&identity)
                .await
                .map_err(|_| ())?;
            *stage.lock().unwrap_or_else(|e| e.into_inner()) = "framework_identity";
            let config = better_auth::AuthConfig::new("synthetic-node-session-secret-012345")
                .base_url("http://localhost:12345")
                .base_path("/auth");
            let people =
                receipt_identity_fixture::create(&identity, config, needles.clone()).await?;
            Ok((identity, people))
        }
        .with_subscriber(early_guard.subscriber())
        .await;
        if !early_guard.safe_and_observed() {
            return Err(());
        }
        let (identity, people) = initial?;
        for person in [&people.first, &people.second] {
            needles.push(person.cookie().to_owned());
            if let Some((_, token)) = person.cookie().split_once('=') {
                needles.push(token.to_owned())
            }
            needles.push(person.session_id.clone());
        }
        let guard = super::receipt_trace::Guard::new(needles);
        let result: Result<(), ()> = async {
            *stage.lock().unwrap_or_else(|e| e.into_inner()) = "provision";
            let ledger = crate::business::BusinessLedger::open_postgres(&identity)
                .await
                .map_err(|_| ())?;
            let a = ledger
                .provision_postgres(&people.first.proof, &people.first.org, "fixture-reserve-a")
                .await
                .map_err(|_| ())?;
            let b = ledger
                .provision_postgres(
                    &people.second.proof,
                    &people.second.org,
                    "fixture-reserve-b",
                )
                .await
                .map_err(|_| ())?;
            if a == b {
                return Err(());
            }
            let nonce = crate::control::initializer::checked_identity(&identity)
                .await
                .map_err(|_| ())?
                .3;
            target.check()?;
            if config_digest(&file, &path, meta.dev(), meta.ino())? != input_hash {
                return Err(());
            }
            *stage.lock().unwrap_or_else(|e| e.into_inner()) = "private_output";
            let obj = v.as_object_mut().ok_or(())?;
            for (k, value) in [
                ("principal_a", people.first.principal.as_str()),
                ("principal_b", people.second.principal.as_str()),
                ("membership_a", people.first.member.as_str()),
                ("membership_b", people.second.member.as_str()),
                (
                    "membership_b_in_a",
                    people.second_member_in_first_org.as_str(),
                ),
                ("organization_a", people.first.org.as_str()),
                ("organization_b", people.second.org.as_str()),
                ("session_a", people.first.cookie()),
                ("session_b", people.second.cookie()),
                ("tenant_a", a.as_str()),
                ("tenant_b", b.as_str()),
                ("identity_nonce", nonce.as_str()),
            ] {
                obj.insert(k.into(), value.into());
            }
            let out = serde_json::to_vec(&v).map_err(|_| ())?;
            if out.len() > 65536 {
                return Err(());
            }
            file.seek(SeekFrom::Start(0)).map_err(|_| ())?;
            file.set_len(0).map_err(|_| ())?;
            file.write_all(&out).map_err(|_| ())?;
            file.sync_all().map_err(|_| ())?;
            use sha2::Digest;
            let output_hash: [u8; 32] = sha2::Sha256::digest(&out).into();
            if config_digest(&file, &path, meta.dev(), meta.ino())? != output_hash {
                return Err(());
            }
            Ok(())
        }
        .with_subscriber(guard.subscriber())
        .await;
        if !guard.safe_and_observed() {
            return Err(());
        }
        result
    }
    .await;
    assert!(
        outcome.is_ok(),
        "framework fixture seed failed at {}; details suppressed",
        *stage.lock().unwrap_or_else(|e| e.into_inner())
    );
}
