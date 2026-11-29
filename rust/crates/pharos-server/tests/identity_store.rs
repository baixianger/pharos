#![cfg(feature = "identity")]
use better_auth::seaorm::sea_orm::{ConnectionTrait, Statement};
use pharos_server::identity::IdentityStore;
use rusqlite::Connection;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

fn test_dir() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-identity-runtime")
        .join(format!("store-{}", uuid::Uuid::new_v4()));
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    path
}
#[tokio::test]
async fn fresh_store_reopens_and_rejects_unknown_or_insecure() {
    let root = test_dir();
    let path = root.join("identity.sqlite");
    let store = IdentityStore::initialize(&path).await.unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut options = better_auth::seaorm::sea_orm::ConnectOptions::new(format!(
        "sqlite://{}?mode=rw",
        path.display()
    ));
    options.sqlx_logging(false);
    let database = better_auth::seaorm::sea_orm::Database::connect(options)
        .await
        .unwrap();
    let row = database
        .query_one_raw(Statement::from_string(
            database.get_database_backend(),
            "PRAGMA foreign_keys".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "foreign_keys").unwrap(), 1);
    database.close().await.unwrap();
    drop(store);
    assert!(
        IdentityStore::initialize(&path).await.is_err(),
        "existing file must never be adopted"
    );
    let reopened = IdentityStore::open(&path).await.unwrap();
    let mut options = better_auth::seaorm::sea_orm::ConnectOptions::new(format!(
        "sqlite://{}?mode=rw",
        path.display()
    ));
    options.sqlx_logging(false);
    let reopened_db = better_auth::seaorm::sea_orm::Database::connect(options)
        .await
        .unwrap();
    let row = reopened_db
        .query_one_raw(Statement::from_string(
            reopened_db.get_database_backend(),
            "PRAGMA foreign_keys".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "foreign_keys").unwrap(), 1);
    let invalid = reopened_db.execute_unprepared("INSERT INTO session (id, expiresAt, token, createdAt, updatedAt, userId) VALUES ('fk-test', '2030-01-01', 'fk-test', '2026-01-01', '2026-01-01', 'missing-user')").await;
    let error = invalid.expect_err("a missing user must violate the foreign key after reconnect");
    assert!(
        error.to_string().contains("FOREIGN KEY constraint failed"),
        "unexpected database error: {error}"
    );
    reopened_db.close().await.unwrap();
    drop(reopened);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    assert!(
        IdentityStore::open(&path).await.is_err(),
        "unknown version must fail"
    );
    let empty = root.join("empty.sqlite");
    fs::write(&empty, []).unwrap();
    fs::set_permissions(&empty, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        IdentityStore::open(&empty).await.is_err(),
        "uninitialised file must fail"
    );
    assert!(
        IdentityStore::initialize(&empty).await.is_err(),
        "partial file must not be overwritten"
    );
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 2).unwrap();
    drop(conn);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        IdentityStore::open(&path).await.is_err(),
        "insecure mode must fail"
    );
}
#[tokio::test]
async fn schema_and_manifest_tampered_together_are_rejected() {
    let path = test_dir().join("identity.sqlite");
    let store = IdentityStore::initialize(&path).await.unwrap();
    drop(store);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("DROP INDEX member_organizationId_idx")
        .unwrap();
    let mut stmt = conn.prepare("SELECT type, name, tbl_name, coalesce(sql, '') FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name").unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?])
        })
        .unwrap();
    let catalog: Vec<_> = rows.collect::<Result<_, _>>().unwrap();
    conn.execute(
        "UPDATE pharos_identity_manifest SET schema_snapshot = ?1",
        [serde_json::to_string(&catalog).unwrap()],
    )
    .unwrap();
    drop(stmt);
    drop(conn);
    assert!(
        IdentityStore::open(&path).await.is_err(),
        "forged snapshot must not bless changed schema"
    );
}
