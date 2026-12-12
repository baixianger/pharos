//! Conservative local retention: expired identity sessions and fully consumed
//! outbox events. User content (messages/threads/tasks) is never touched here.
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Options {
    pub session_days: i64,
    pub outbox_days: i64,
    /// Off by default: user messages are only removed when explicitly enabled.
    pub messages_days: Option<i64>,
    pub dry_run: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self { session_days: 30, outbox_days: 180, messages_days: None, dry_run: false }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub path: PathBuf,
    pub sessions: u64,
    pub outbox: u64,
    pub messages: u64,
    pub skipped: Option<String>,
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .map(|v| v != 0)
    .unwrap_or(false)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    conn.prepare(&format!("PRAGMA table_info({table})"))
        .ok()
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(1))
                .ok()
                .map(|rows| rows.flatten().any(|name| name == column))
        })
        .unwrap_or(false)
}

pub fn retain_file(path: &Path, options: &Options) -> Result<Report, String> {
    let mut report = Report { path: path.to_path_buf(), ..Report::default() };
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_millis(250)).map_err(|e| e.to_string())?;
    let sessions = if has_table(&conn, "session") && has_column(&conn, "session", "expiresAt") {
        let cutoff = format!("-{} days", options.session_days.max(1));
        let expired = "CASE WHEN typeof(expiresAt)='text' THEN datetime(expiresAt) ELSE datetime(expiresAt,'unixepoch') END < datetime('now', ?1)";
        let count: i64 = conn.query_row(&format!("SELECT count(*) FROM session WHERE {expired}"), [&cutoff], |row| row.get(0)).unwrap_or(0);
        let count = count.max(0) as u64;
        if !options.dry_run && count > 0 {
            conn.execute(&format!("DELETE FROM session WHERE {expired}"), [&cutoff]).map_err(|e| e.to_string())?;
        }
        count
    } else { 0 };
    let outbox = if has_table(&conn, "hosted_outbox") && has_column(&conn, "hosted_outbox", "created_at") && has_table(&conn, "hosted_outbox_cursors") {
        let cutoff = format!("-{} days", options.outbox_days.max(1));
        // Only events that every registered consumer has already passed; events
        // for channels without any consumer cursor are kept.
        let eligible = "created_at < (strftime('%s','now') - ?1 * 86400) AND EXISTS(SELECT 1 FROM hosted_outbox_cursors c WHERE c.channel_id=hosted_outbox.channel_id) AND NOT EXISTS(SELECT 1 FROM hosted_outbox_cursors c WHERE c.channel_id=hosted_outbox.channel_id AND c.sequence < hosted_outbox.sequence)";
        let days: i64 = options.outbox_days.max(1);
        let count: i64 = conn.query_row(&format!("SELECT count(*) FROM hosted_outbox WHERE {eligible}"), [days], |row| row.get(0)).unwrap_or(0);
        let count = count.max(0) as u64;
        if !options.dry_run && count > 0 {
            conn.execute(&format!("DELETE FROM hosted_outbox WHERE {eligible}"), [days]).map_err(|e| e.to_string())?;
        }
        count
    } else { 0 };
    let messages = if let Some(days) = options.messages_days.filter(|v| *v > 0) {
        if has_table(&conn, "chat_messages") && has_table(&conn, "chat_threads") {
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let eligible = "ts < (strftime('%s','now') - ?1 * 86400) AND reply_to_message_id IS NULL AND id NOT IN (SELECT root_message_id FROM chat_threads WHERE root_message_id IS NOT NULL) AND NOT EXISTS (SELECT 1 FROM chat_messages r WHERE r.reply_to_message_id = chat_messages.id)";
            let count: i64 = tx.query_row(&format!("SELECT count(*) FROM chat_messages WHERE {eligible}"), [days], |row| row.get(0)).unwrap_or(0);
            let count = count.max(0) as u64;
            if !options.dry_run && count > 0 {
                for table in ["hosted_message_authors", "guest_message_authors", "guest_human_message_authors"] {
                    if has_table(&tx, table) {
                        tx.execute(&format!("DELETE FROM {table} WHERE message_id IN (SELECT id FROM chat_messages WHERE {eligible})"), [days]).map_err(|e| e.to_string())?;
                    }
                }
                tx.execute(&format!("DELETE FROM chat_messages WHERE {eligible}"), [days]).map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            count
        } else { 0 }
    } else { 0 };
    report.sessions = sessions;
    report.outbox = outbox;
    report.messages = messages;
    Ok(report)
}

pub fn retain_tree(root: &Path, options: &Options) -> Vec<Report> {
    let mut reports = Vec::new();
    for path in super::sqlite_maintenance::find_databases(root) {
        match retain_file(&path, options) {
            Ok(report) if report.sessions > 0 || report.outbox > 0 || report.messages > 0 => reports.push(report),
            Ok(_) => {}
            Err(error) => reports.push(Report { path, skipped: Some(error), ..Report::default() }),
        }
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removes_expired_sessions_and_consumed_outbox_only() {
        let dir = std::env::temp_dir().join(format!("pharos-retention-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collaboration.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE session(id TEXT PRIMARY KEY, expiresAt TEXT); INSERT INTO session VALUES('old','2020-01-01T00:00:00Z'),('new','2999-01-01T00:00:00Z'); CREATE TABLE hosted_outbox(sequence INTEGER PRIMARY KEY, channel_id TEXT, created_at REAL); CREATE TABLE hosted_outbox_cursors(channel_id TEXT, consumer_key TEXT, sequence INTEGER, PRIMARY KEY(channel_id,consumer_key)); INSERT INTO hosted_outbox VALUES(1,'c',1),(2,'c',strftime('%s','now')); INSERT INTO hosted_outbox_cursors VALUES('c','ui',2);").unwrap();
        }
        let report = retain_file(&path, &Options::default()).unwrap();
        assert_eq!(report.sessions, 1);
        assert_eq!(report.outbox, 1);
        let conn = Connection::open(&path).unwrap();
        let sessions: i64 = conn.query_row("SELECT count(*) FROM session", [], |r| r.get(0)).unwrap();
        let outbox: i64 = conn.query_row("SELECT count(*) FROM hosted_outbox", [], |r| r.get(0)).unwrap();
        assert_eq!((sessions, outbox), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn message_retention_keeps_roots_targets_and_recent() {
        let dir = std::env::temp_dir().join(format!("pharos-retention-msg-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE chat_messages(id TEXT PRIMARY KEY, channel_id TEXT, thread_id TEXT, ts REAL, reply_to_message_id TEXT); CREATE TABLE chat_threads(channel_id TEXT, id TEXT, root_message_id TEXT); CREATE TABLE hosted_message_authors(message_id TEXT PRIMARY KEY); INSERT INTO chat_messages VALUES('old-normal','c',NULL,1,NULL),('old-root','c',NULL,1,NULL),('old-replied','c',NULL,1,NULL),('old-reply','c',NULL,1,'old-replied'),('new','c',NULL,strftime('%s','now'),NULL); INSERT INTO chat_threads VALUES('c','t','old-root'); INSERT INTO hosted_message_authors VALUES('old-normal');").unwrap();
        }
        let options = Options { messages_days: Some(30), ..Options::default() };
        let report = retain_file(&path, &options).unwrap();
        assert_eq!(report.messages, 1);
        let conn = Connection::open(&path).unwrap();
        let ids: Vec<String> = conn.prepare("SELECT id FROM chat_messages ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(ids, vec!["new", "old-replied", "old-reply", "old-root"]);
        let authors: i64 = conn.query_row("SELECT count(*) FROM hosted_message_authors", [], |r| r.get(0)).unwrap();
        assert_eq!(authors, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
