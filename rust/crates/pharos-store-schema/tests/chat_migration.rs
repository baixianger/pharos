use pharos_store_schema::{PHASE0_DDL, SESSION_LIFECYCLE_DDL, migrate_chat_v3};
use rusqlite::Connection;

#[test]
fn existing_v3_open_repairs_archived_pending_and_installs_the_shared_guard() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate_chat_v3(&mut db).unwrap();
    db.execute_batch("DROP TRIGGER IF EXISTS chat_archive_cancels_pending;
        INSERT INTO channels VALUES ('c','Channel',1,0);
        INSERT INTO chat_threads(id,channel_id,title,status,created_at,updated_at) VALUES('t','c','Child','archived',1,2);
        INSERT INTO chat_wake_deliveries(conversation_kind,channel_id,thread_id,conversation_id,message_id,member_id,session_id,state) VALUES
        ('thread','c','t','t','m1','pending','s1','pending'),
        ('thread','c','t','t','m2','flight','s2','in_flight'),
        ('thread','c','t','t','m3','unknown','s3','uncertain');").unwrap();
    migrate_chat_v3(&mut db).unwrap();
    let saved: Vec<(String, String)> = db
        .prepare("SELECT member_id,state FROM chat_wake_deliveries ORDER BY member_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        saved,
        vec![
            ("flight".into(), "in_flight".into()),
            ("pending".into(), "failed".into()),
            ("unknown".into(), "uncertain".into())
        ]
    );
    db.execute_batch("UPDATE chat_threads SET status='open';
        INSERT INTO chat_wake_deliveries(conversation_kind,channel_id,thread_id,conversation_id,message_id,member_id,session_id,state) VALUES ('thread','c','t','t','m4','fresh','s4','pending');
        UPDATE chat_threads SET status='archived';").unwrap();
    let fresh: String = db
        .query_row(
            "SELECT state FROM chat_wake_deliveries WHERE member_id='fresh'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fresh, "failed");
    migrate_chat_v3(&mut db).unwrap();
    assert!(
        !db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

fn legacy(version: u32) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(PHASE0_DDL).unwrap();
    if version == 2 {
        db.execute_batch(SESSION_LIFECYCLE_DDL).unwrap();
    }
    db.execute(
        "INSERT INTO schema_migrations VALUES (?1,'legacy','before')",
        [version],
    )
    .unwrap();
    db.execute_batch("INSERT INTO rooms VALUES ('room-uuid','A room',1.25,0);
        INSERT INTO rooms VALUES ('removed-room','Old room',0,1);
        INSERT INTO memberships VALUES ('membership-uuid','room-uuid','agent','Builder','agent',1);
        INSERT INTO messages VALUES ('m1','room-uuid','human','Human','main marker',2.5,NULL,'[\"agent\"]','[]');
        INSERT INTO messages VALUES ('m2','room-uuid','agent','Builder','reply marker',2.5,'m1','[]','[]');
        INSERT INTO session_bindings VALUES ('room-uuid','native-session','agent','Builder');").unwrap();
    db
}

fn supplemental(db: &Connection) {
    db.execute_batch(include_str!("fixtures/legacy_chat_supplement.sql"))
        .unwrap();
}

fn scalar(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn legacy_room_becomes_channel_without_child() {
    for version in [1, 2] {
        let mut db = legacy(version);
        supplemental(&db);
        migrate_chat_v3(&mut db).unwrap();
        assert_eq!(
            scalar(&db, "SELECT title FROM channels WHERE id='room-uuid'"),
            "A room"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT group_concat(id,',') FROM (SELECT id FROM chat_messages WHERE channel_id='room-uuid' AND thread_id IS NULL ORDER BY rowid)"
            ),
            "m1,m2"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT reply_to_message_id FROM chat_messages WHERE id='m2'"
            ),
            "m1"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT target_member_ids_json FROM chat_messages WHERE id='m1'"
            ),
            "[\"agent\"]"
        );
        assert_eq!(
            scalar(&db, "SELECT CAST(count(*) AS TEXT) FROM chat_threads"),
            "0"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(deleted AS TEXT) FROM channel_memberships WHERE id='membership-uuid'"
            ),
            "1"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(deleted AS TEXT) FROM channels WHERE id='removed-room'"
            ),
            "1"
        );
        assert_eq!(
            scalar(&db, "SELECT channel_id FROM channel_github_repos"),
            "room-uuid"
        );
        assert_eq!(
            scalar(&db, "SELECT channel_id FROM channel_kanban_cards"),
            "room-uuid"
        );
        assert_eq!(
            scalar(&db, "SELECT status FROM github_webhook_channel_dispatches"),
            "uncertain"
        );
        assert_eq!(
            scalar(&db, "SELECT session_id FROM chat_session_bindings"),
            "native-session"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(sequence AS TEXT) FROM chat_session_hook_events"
            ),
            "19"
        );
        assert_eq!(
            scalar(&db, "SELECT exhausted_reason FROM chat_auto_chains"),
            "approval_required"
        );
        assert_eq!(
            scalar(&db, "SELECT CAST(version AS TEXT) FROM chat_binding_epochs"),
            "7"
        );
        assert_eq!(
            scalar(&db, "SELECT message_id FROM chat_reply_idempotency"),
            "m2"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE type='table' AND name IN ('rooms','memberships','messages')"
            ),
            "0"
        );
    }
}

#[test]
fn migration_preserves_uncertainty_and_revokes_legacy_caps() {
    let mut db = legacy(2);
    supplemental(&db);
    migrate_chat_v3(&mut db).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT state||'|'||session_id||'|'||host_id||'|'||provider||'|'||binding_version||'|'||error FROM chat_wake_deliveries WHERE message_id='m1'"
        ),
        "uncertain|native-session|owner-host|codex|7|submission_unknown"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT state FROM chat_wake_deliveries WHERE message_id='m2'"
        ),
        "in_flight"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT session_id||'|'||host_id||'|'||provider||'|'||version FROM chat_member_bindings"
        ),
        "native-session|owner-host|codex|7"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT revocation_reason FROM chat_member_tokens WHERE token_hash='fixture-hash' AND revoked_at IS NOT NULL"
        ),
        "schema_v3_conversation_scope_migration"
    );
    let json: serde_json::Value = serde_json::from_str(&scalar(
        &db,
        "SELECT response_json FROM chat_send_idempotency",
    ))
    .unwrap();
    assert_eq!(
        json["message"]["conversation"],
        serde_json::json!({"kind":"channel","channelId":"room-uuid"})
    );
    assert!(json["message"].get("threadId").is_none());
    assert_eq!(
        scalar(
            &db,
            "SELECT legacy_response_json FROM chat_send_idempotency"
        ),
        "{\"message\":{\"id\":\"m1\",\"threadId\":\"A room\",\"text\":\"main marker\"}}"
    );
}

#[test]
fn migration_is_atomic_and_idempotent() {
    for version in [1, 2] {
        let mut db = legacy(version);
        // Failure after copying rooms must roll the entire transaction back.
        db.execute_batch("UPDATE messages SET room_id='missing' WHERE id='m2'")
            .unwrap();
        assert!(migrate_chat_v3(&mut db).is_err());
        assert_eq!(
            scalar(&db, "SELECT name FROM rooms WHERE id='room-uuid'"),
            "A room"
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(max(version) AS TEXT) FROM schema_migrations"
            ),
            version.to_string()
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(count(*) AS TEXT) FROM sqlite_master WHERE name='channels'"
            ),
            "0"
        );
        db.execute_batch("UPDATE messages SET room_id='room-uuid' WHERE id='m2'")
            .unwrap();
        migrate_chat_v3(&mut db).unwrap();
        let changes = db.total_changes();
        let schema = scalar(&db, "SELECT group_concat(sql) FROM sqlite_master");
        migrate_chat_v3(&mut db).unwrap();
        assert_eq!(db.total_changes(), changes);
        assert_eq!(
            scalar(&db, "SELECT group_concat(sql) FROM sqlite_master"),
            schema
        );
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(max(version) AS TEXT) FROM schema_migrations"
            ),
            "3"
        );
        db.execute_batch("INSERT INTO schema_migrations VALUES (4,'future','tomorrow')")
            .unwrap();
        let before = db.total_changes();
        assert!(migrate_chat_v3(&mut db).is_err());
        assert_eq!(db.total_changes(), before);
    }
}

#[test]
fn replica_only_and_empty_databases_migrate() {
    for mut db in [legacy(1), legacy(2), Connection::open_in_memory().unwrap()] {
        migrate_chat_v3(&mut db).unwrap();
        assert_eq!(
            scalar(
                &db,
                "SELECT CAST(max(version) AS TEXT) FROM schema_migrations"
            ),
            "3"
        );
        assert_eq!(
            scalar(&db, "SELECT CAST(count(*) AS TEXT) FROM chat_member_tokens"),
            "0"
        );
    }
}

#[test]
fn historical_named_session_binding_uses_original_channel_uuid() {
    let mut db = legacy(2);
    db.execute("UPDATE session_bindings SET thread_id='A room'", [])
        .unwrap();
    migrate_chat_v3(&mut db).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT conversation_kind||'|'||channel_id||'|'||conversation_id||'|'||session_id FROM chat_session_bindings"
        ),
        "channel|room-uuid|room-uuid|native-session"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT channel_id FROM chat_legacy_channel_map WHERE legacy_name='A room'"
        ),
        "room-uuid"
    );
}

#[test]
fn legacy_initializer_cannot_recreate_or_write_the_old_schema() {
    let mut db = legacy(2);
    migrate_chat_v3(&mut db).unwrap();
    let before = scalar(&db, "SELECT group_concat(sql) FROM sqlite_master");
    assert!(
        db.execute_batch(PHASE0_DDL).is_err(),
        "old chat opens must fail instead of creating a second empty mailbox"
    );
    assert_eq!(
        scalar(&db, "SELECT group_concat(sql) FROM sqlite_master"),
        before
    );
    assert!(
        db.execute("INSERT INTO rooms VALUES ('bad','must reject',0,0)", [])
            .is_err()
    );
    assert_eq!(
        scalar(&db, "SELECT CAST(count(*) AS TEXT) FROM channels"),
        "2"
    );
}

#[test]
fn old_five_column_wakes_and_provider_ids_are_preserved() {
    let mut db = legacy(1);
    db.execute_batch("CREATE TABLE thread_wake_deliveries (thread_id TEXT NOT NULL,message_id TEXT NOT NULL,member_id TEXT NOT NULL,session_id TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','in_flight','uncertain','completed')),PRIMARY KEY(thread_id,message_id,member_id));
        INSERT INTO thread_wake_deliveries VALUES ('room-uuid','m1','agent','native-session','uncertain');
        CREATE TABLE thread_send_idempotency (thread_id TEXT NOT NULL,idempotency_key TEXT NOT NULL,sender_id TEXT NOT NULL,text_hash TEXT NOT NULL,message_id TEXT NOT NULL,created_at REAL NOT NULL,response_json TEXT,PRIMARY KEY(thread_id,idempotency_key));
        INSERT INTO thread_send_idempotency VALUES ('room-uuid','key','human','hash','m1',2.0,'{\"message\":{\"id\":\"m1\",\"text\":\"main marker\",\"threadId\":\"A room\"},\"provider\":{\"id\":\"native-message\",\"text\":\"vendor content\",\"threadId\":\"native-vendor-thread\",\"message\":{\"id\":\"nested\",\"text\":\"nested content\",\"threadId\":\"nested-native\"}}}');").unwrap();
    migrate_chat_v3(&mut db).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT state||'|'||session_id FROM chat_wake_deliveries"
        ),
        "uncertain|native-session"
    );
    let value: serde_json::Value = serde_json::from_str(&scalar(
        &db,
        "SELECT response_json FROM chat_send_idempotency",
    ))
    .unwrap();
    assert_eq!(value["provider"]["threadId"], "native-vendor-thread");
    assert_eq!(value["provider"]["message"]["threadId"], "nested-native");
    assert_eq!(value["message"]["conversation"]["channelId"], "room-uuid");
}

#[test]
fn migration_fixture_reopens_after_cutover() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.sqlite3");
    let legacy = legacy(2);
    supplemental(&legacy);
    legacy
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    drop(legacy);
    let mut db = Connection::open(&path).unwrap();
    migrate_chat_v3(&mut db).unwrap();
    drop(db);
    let mut db = Connection::open(&path).unwrap();
    migrate_chat_v3(&mut db).unwrap();
    assert_eq!(
        scalar(
            &db,
            "SELECT state FROM chat_wake_deliveries WHERE message_id='m1'"
        ),
        "uncertain"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT CAST(count(*) AS TEXT) FROM chat_messages WHERE channel_id='room-uuid' AND thread_id IS NULL"
        ),
        "2"
    );
    assert_eq!(
        scalar(&db, "SELECT contracts_version FROM chat_schema_meta"),
        "0.2.0"
    );
    drop(db);
    if let Some(evidence) = std::env::var_os("PHAROS_MIGRATION_FIXTURE_PATH") {
        std::fs::copy(path, evidence).unwrap();
    }
}

#[test]
fn retained_message_receipts_use_the_canonical_wire_spelling() {
    for (old, canonical) in [
        ("pending", "pending"),
        ("delivered", "delivered"),
        ("consumed", "consumed"),
        ("delivery_uncertain", "deliveryUncertain"),
        ("delivery_rejected", "deliveryRejected"),
        ("delivery_mixed", "deliveryMixed"),
        ("unverified_fallback", "unverifiedFallback"),
        ("future_unknown_receipt", "future_unknown_receipt"),
    ] {
        for wrapped in [false, true] {
            let mut db = legacy(2);
            supplemental(&db);
            let message = serde_json::json!({
                "id": "m1", "threadId": "A room", "text": "main marker",
                "receipt": old,
                "provider": {"receipt": old, "threadId": "native-vendor"}
            });
            let original = if wrapped {
                serde_json::json!({"message": message, "provider": {"receipt": old}})
            } else {
                message
            };
            let original = original.to_string();
            db.execute(
                "UPDATE thread_send_idempotency SET response_json=?1",
                [&original],
            )
            .unwrap();
            migrate_chat_v3(&mut db).unwrap();
            let value: serde_json::Value = serde_json::from_str(&scalar(
                &db,
                "SELECT response_json FROM chat_send_idempotency",
            ))
            .unwrap();
            let migrated = if wrapped { &value["message"] } else { &value };
            assert_eq!(migrated["receipt"], canonical, "{old}, wrapped={wrapped}");
            assert_eq!(
                migrated["conversation"],
                serde_json::json!({"kind":"channel","channelId":"room-uuid"})
            );
            assert_eq!(migrated["provider"]["receipt"], old);
            assert_eq!(migrated["provider"]["threadId"], "native-vendor");
            if wrapped {
                assert_eq!(value["provider"]["receipt"], old);
            }
            assert_eq!(
                scalar(
                    &db,
                    "SELECT legacy_response_json FROM chat_send_idempotency"
                ),
                original
            );
            migrate_chat_v3(&mut db).unwrap();
            assert_eq!(
                scalar(
                    &db,
                    "SELECT legacy_response_json FROM chat_send_idempotency"
                ),
                original
            );
        }
    }
}
