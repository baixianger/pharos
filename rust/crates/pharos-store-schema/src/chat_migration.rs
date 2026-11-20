//! Shared atomic Channel/Thread migration for both canonical store entry points.
//!
//! Historical SQL is immutable. The immediate transaction serializes concurrent
//! opens; guarded historical views prevent old initializers from writing again.

use crate::{PHASE0_DDL, SESSION_LIFECYCLE_DDL};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

pub const CHAT_SCHEMA_VERSION: u32 = 3;
pub const CHAT_CONTRACTS_VERSION: &str = "0.2.0";
pub const CHAT_V3_DDL: &str = include_str!("chat_v3.sql");
pub const LEGACY_CAPABILITY_REVOCATION: &str = "schema_v3_conversation_scope_migration";

fn exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
}

fn columns(conn: &Connection, name: &str) -> rusqlite::Result<Vec<String>> {
    // All identifiers come from the static mapping below, never from a request.
    conn.prepare(&format!("PRAGMA table_info(\"{name}\")"))?
        .query_map([], |r| r.get(1))?
        .collect()
}

/// Copy a historical table into its canonical v3 counterpart. Missing optional
/// supplemental columns use the target DDL defaults; retained columns are exact.
fn copy_table(conn: &Connection, old: &str, new: &str, scoped: bool) -> rusqlite::Result<()> {
    if !exists(conn, old)? {
        return Ok(());
    }
    if old == "session_bindings" {
        let ambiguous:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM session_bindings s JOIN rooms a ON a.id=s.thread_id JOIN rooms b ON b.name=s.thread_id WHERE a.id!=b.id)",[],|r|r.get(0))?;
        if ambiguous {
            return Err(rusqlite::Error::InvalidParameterName(
                "ambiguous historical Session binding destination".into(),
            ));
        }
    }
    let source = columns(conn, old)?;
    let target = columns(conn, new)?;
    let mut names = Vec::new();
    let mut expressions = Vec::new();
    for column in &target {
        let expression = match column.as_str() {
            "conversation_id" | "channel_id" if old == "session_bindings" => Some(
                "COALESCE((SELECT id FROM rooms WHERE id=session_bindings.thread_id),(SELECT id FROM rooms WHERE name=session_bindings.thread_id))".to_owned()
            ),
            "conversation_id" if old == "messages" => None,
            "conversation_kind" if scoped => Some("'channel'".to_owned()),
            "conversation_id" if scoped => Some("thread_id".to_owned()),
            "channel_id" if source.iter().any(|c|c=="room_id" || c=="thread_id") => Some(
                if source.iter().any(|c| c == "room_id") {
                    "room_id"
                } else {
                    "thread_id"
                }
                .to_owned(),
            ),
            "thread_id" if scoped || old == "messages" => Some("NULL".to_owned()),
            "title" if old == "rooms" => Some("name".to_owned()),
            "legacy_response_json" if source.iter().any(|c| c == "response_json") => {
                Some("response_json".to_owned())
            }
            _ if source.contains(column) => Some(format!("\"{column}\"")),
            _ => None,
        };
        if let Some(expression) = expression {
            names.push(format!("\"{column}\""));
            expressions.push(expression);
        }
    }
    // Explicit rowid ordering preserves equal-timestamp ordering from old stores.
    conn.execute_batch(&format!(
        "INSERT INTO \"{new}\" ({}) SELECT {} FROM \"{old}\" ORDER BY rowid",
        names.join(","),
        expressions.join(",")
    ))?;
    Ok(())
}

fn rewrite_response(value: &mut serde_json::Value, channel: &str) {
    // Known first-party envelopes have exactly one top-level `message` slot.
    // Never descend into provider payloads that can contain the same keys.
    let message = if value.get("message").is_some() {
        value.get_mut("message").expect("present message")
    } else {
        value
    };
    if let Some(object) = message.as_object_mut()
        && object.contains_key("id")
        && object.contains_key("text")
        && object.remove("threadId").is_some()
    {
        object.insert(
            "conversation".into(),
            serde_json::json!({"kind":"channel","channelId":channel}),
        );
        // Historical first-party receipts used snake_case. Preserve their
        // meaning under the canonical wire spelling; unknown values remain
        // unknown rather than inventing a pending/delivered outcome. This is
        // deliberately confined to the recognized message envelope.
        let canonical_receipt = match object.get("receipt").and_then(serde_json::Value::as_str) {
            Some("delivery_uncertain") => Some("deliveryUncertain"),
            Some("delivery_rejected") => Some("deliveryRejected"),
            Some("delivery_mixed") => Some("deliveryMixed"),
            Some("unverified_fallback") => Some("unverifiedFallback"),
            _ => None,
        };
        if let Some(receipt) = canonical_receipt {
            object.insert("receipt".into(), serde_json::Value::String(receipt.into()));
        }
    }
}

pub fn migrate_chat_v3(conn: &mut Connection) -> rusqlite::Result<()> {
    // PRAGMA foreign_keys cannot be enabled inside a transaction.
    if !conn.is_autocommit() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    conn.pragma_update(None, "foreign_keys", true)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: u32 = if exists(&tx, "schema_migrations")? {
        tx.query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )?
    } else {
        0
    };
    if version > CHAT_SCHEMA_VERSION {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "unsupported schema {version}; this binary supports at most {CHAT_SCHEMA_VERSION}"
        )));
    }
    if version == CHAT_SCHEMA_VERSION {
        let contract: Option<(u32, String)> = tx
            .query_row(
                "SELECT schema_version,contracts_version FROM chat_schema_meta WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if contract != Some((CHAT_SCHEMA_VERSION, CHAT_CONTRACTS_VERSION.into())) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.execute_batch(include_str!("chat_lifecycle.sql"))?;
        tx.execute_batch(include_str!("chat_read_capabilities.sql"))?;
        tx.execute_batch(include_str!("pairing_receipts.sql"))?;
        return tx.commit();
    }
    // Old chat opens sometimes recorded v2 without applying the additive v2
    // lifecycle DDL. IF NOT EXISTS repairs that omission within this transaction.
    tx.execute_batch(PHASE0_DDL)?;
    tx.execute_batch(SESSION_LIFECYCLE_DDL)?;
    tx.execute_batch(CHAT_V3_DDL)?;
    let mappings = [
        ("rooms", "channels", false),
        ("memberships", "channel_memberships", false),
        ("messages", "chat_messages", false),
        ("session_bindings", "chat_session_bindings", true),
        ("thread_migrations", "chat_migrations", false),
        (
            "thread_session_hook_events",
            "chat_session_hook_events",
            false,
        ),
        ("thread_member_bindings", "chat_member_bindings", true),
        ("thread_binding_epochs", "chat_binding_epochs", true),
        ("thread_auto_chains", "chat_auto_chains", true),
        ("thread_superagent_configs", "chat_superagent_configs", true),
        ("thread_wake_deliveries", "chat_wake_deliveries", true),
        ("thread_member_tokens", "chat_member_tokens", true),
        ("thread_reply_idempotency", "chat_reply_idempotency", true),
        ("thread_send_idempotency", "chat_send_idempotency", true),
        ("thread_github_repos", "channel_github_repos", false),
        (
            "github_webhook_thread_dispatches",
            "github_webhook_channel_dispatches",
            false,
        ),
        ("thread_kanban_cards", "channel_kanban_cards", false),
    ];
    for (old, new, scoped) in mappings {
        copy_table(&tx, old, new, scoped)?;
    }
    tx.execute(
        "INSERT INTO chat_legacy_channel_map SELECT name,id FROM rooms",
        [],
    )?;
    tx.execute("UPDATE chat_member_tokens SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason=?1", [LEGACY_CAPABILITY_REVOCATION])?;
    for table in ["chat_send_idempotency", "chat_reply_idempotency"] {
        let rows: Vec<(i64, String, String)> = tx
            .prepare(&format!(
                "SELECT rowid,channel_id,response_json FROM {table} WHERE response_json IS NOT NULL"
            ))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (rowid, channel, json) in rows {
            let mut value = serde_json::from_str(&json)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            rewrite_response(&mut value, &channel);
            tx.execute(
                &format!("UPDATE {table} SET response_json=?1 WHERE rowid=?2"),
                rusqlite::params![value.to_string(), rowid],
            )?;
        }
    }
    // No old alias tables remain for a stale consumer to write through.
    for (old, _, _) in mappings.into_iter().rev() {
        tx.execute_batch(&format!("DROP TABLE IF EXISTS \"{old}\""))?;
    }
    // Old chat binaries did not check MAX(schema_migrations). Reserve the
    // retired names as non-readable, non-writable guards, never data aliases.
    // Their PHASE0 index initialization now fails before supplemental writes.
    tx.execute_batch("CREATE VIEW rooms AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS name,NULL AS created_at,NULL AS deleted;
        CREATE VIEW memberships AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS room_id,NULL AS member_id,NULL AS nick,NULL AS kind,NULL AS deleted;
        CREATE VIEW messages AS SELECT RAISE(ABORT,'Pharos schema 3 requires upgraded clients') AS id,NULL AS room_id,NULL AS author_member_id,NULL AS author_nick,NULL AS text,NULL AS ts,NULL AS reply_to_message_id,NULL AS target_member_ids_json,NULL AS attachments_json;")?;
    tx.execute("INSERT INTO schema_migrations VALUES (3,'channel_thread_split',strftime('%Y-%m-%dT%H:%M:%fZ','now'))", [])?;
    tx.execute_batch(include_str!("chat_lifecycle.sql"))?;
    tx.execute_batch(include_str!("chat_read_capabilities.sql"))?;
    tx.execute_batch(include_str!("pairing_receipts.sql"))?;
    let invalid: bool = tx.prepare("PRAGMA foreign_key_check")?.exists([])?;
    if invalid {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.commit()
}
