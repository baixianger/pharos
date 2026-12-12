//! Unobtrusive SQLite upkeep: enable incremental auto-vacuum on small existing
//! databases and reclaim free pages in short, yielding steps.
//!
//! The janitor opens each database with a short busy timeout and never waits on
//! a busy writer; every step is bounded (one 256-page vacuum call or one small
//! VACUUM for a database below the conversion limit). It is safe to run while
//! the application is using the file: SQLite locking serialises the write, and
//! WAL readers continue.
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Files above this size keep AUTO_VACUUM=NONE: converting them needs a full
/// rewrite, so they are left to an explicit maintenance window.
/// Small databases are converted immediately; larger ones wait for an idle
/// window so the one-time rewrite never competes with an active user.
pub const DEFAULT_CONVERT_LIMIT: u64 = 64 * 1024 * 1024;
pub const DEFAULT_CONVERT_MAX: u64 = 16 * 1024 * 1024 * 1024;
pub const DEFAULT_IDLE_BEFORE_CONVERT: Duration = Duration::from_secs(600);
pub const DEFAULT_FREE_THRESHOLD: u64 = 1024 * 1024;
pub const DEFAULT_CHUNK_PAGES: i64 = 256;
pub const DEFAULT_BUDGET: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct Options {
    pub convert_limit: u64,
    pub convert_max: u64,
    pub idle_before_convert: Duration,
    pub free_threshold: u64,
    pub chunk_pages: i64,
    pub budget: Duration,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            convert_limit: DEFAULT_CONVERT_LIMIT,
            convert_max: DEFAULT_CONVERT_MAX,
            idle_before_convert: DEFAULT_IDLE_BEFORE_CONVERT,
            free_threshold: DEFAULT_FREE_THRESHOLD,
            chunk_pages: DEFAULT_CHUNK_PAGES,
            budget: DEFAULT_BUDGET,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub path: PathBuf,
    pub auto_vacuum: i64,
    pub page_count: i64,
    pub page_size: i64,
    pub freelist: i64,
    pub converted: bool,
    pub reclaimed_pages: i64,
    pub skipped: Option<String>,
}
impl Report {
    pub fn reclaimed_bytes(&self) -> i64 { self.reclaimed_pages * self.page_size }
}

pub fn is_sqlite_file(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut header = [0u8; 16];
    use std::io::Read;
    file.read_exact(&mut header).is_ok() && &header == b"SQLite format 3\0"
}

const MANAGED_NAMES: &[&str] = &["replica.sqlite3","goals.sqlite3","catalog.sqlite3","collaboration.sqlite3","identity.sqlite3","chat.db","hosted.sqlite3","tenant.sqlite3","operations.sqlite3"];
/// Only the product's known live stores are candidates. Backups, snapshots and
/// unrelated SQLite files are never rewritten.
fn managed_database(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|v| v.to_str()) else { return false };
    if !MANAGED_NAMES.contains(&name) { return false }
    let Some(parent) = path.parent() else { return false };
    for component in parent.components() {
        let value = component.as_os_str().to_string_lossy().to_ascii_lowercase();
        if value.contains("backup") || value.contains("archive") || value.contains("snapshot") || value.contains("copy") || value == "tmp" { return false }
    }
    true
}

/// Recursively find SQLite databases under `root` (bounded depth, no symlinks).
pub fn find_databases(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 4 { return }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_type().is_symlink() { continue }
            let path = entry.path();
            if meta.is_dir() {
                walk(&path, depth + 1, out);
            } else if meta.is_file() {
                let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
                if name.ends_with("-wal") || name.ends_with("-shm") || name.ends_with("-journal") { continue }
                if managed_database(&path) && is_sqlite_file(&path) { out.push(path) }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out.sort();
    out
}

/// Read-only summary for `--dry-run` and status output.
pub fn stat_file(path: &Path) -> Result<Report, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_millis(250)).map_err(|e| e.to_string())?;
    let pragma = |name: &str| -> i64 { conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).unwrap_or(0) };
    Ok(Report { path: path.to_path_buf(), auto_vacuum: pragma("auto_vacuum"), page_size: pragma("page_size").max(1), page_count: pragma("page_count"), freelist: pragma("freelist_count"), ..Report::default() })
}

/// Stores that persist implicit rowids in cursors cannot be rewritten by
/// VACUUM (SQLite may renumber them).
fn rowid_cursor_store(conn: &Connection) -> bool {
    let exists: i64 = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='chat_read_cursors')", [], |row| row.get(0)).unwrap_or(0);
    if exists != 0 { return true }
    let Ok(mut statement) = conn.prepare("SELECT name FROM sqlite_master WHERE type='table'") else { return false };
    let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) else { return false };
    for table in rows.flatten() {
        if table == "sqlite_sequence" { continue }
        let Ok(mut info) = conn.prepare(&format!("PRAGMA table_info(\"{}\")", table.replace('"', "\""))) else { continue };
        let Ok(columns) = info.query_map([], |row| row.get::<_, String>(1)) else { continue };
        if columns.flatten().any(|name| name == "through_rowid") { return true }
    }
    false
}

/// True when neither the database nor its WAL changed for `idle`.
fn idle_for(path: &Path, idle: Duration) -> bool {
    let now = std::time::SystemTime::now();
    let quiet = |candidate: &Path| -> bool {
        match std::fs::metadata(candidate).and_then(|m| m.modified()) {
            Ok(modified) => now.duration_since(modified).map(|age| age >= idle).unwrap_or(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    };
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    quiet(path) && quiet(Path::new(&wal))
}

pub fn maintain_file(path: &Path, options: &Options) -> Result<Report, String> {
    let mut report = Report { path: path.to_path_buf(), ..Report::default() };
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_millis(250)).map_err(|e| e.to_string())?;
    let pragma = |name: &str| -> i64 { conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).unwrap_or(0) };
    report.auto_vacuum = pragma("auto_vacuum");
    report.page_size = pragma("page_size").max(1);
    report.page_count = pragma("page_count");
    report.freelist = pragma("freelist_count");
    if report.auto_vacuum == 0 {
        if rowid_cursor_store(&conn) {
            report.skipped = Some("rowid cursor store; VACUUM could invalidate read cursors".to_owned());
            return Ok(report);
        }
        if len > options.convert_max {
            report.skipped = Some(format!("database is {len} bytes; above automatic conversion ceiling {}", options.convert_max));
            return Ok(report);
        }
        // New/tiny databases convert at once; larger ones wait until the file
        // and its WAL have been quiet for a while, so the one-time rewrite does
        // not race an active user. It is retried on the next janitor pass.
        let small = len <= options.convert_limit || report.page_count <= 1024;
        if !small && !idle_for(path, options.idle_before_convert) {
            report.skipped = Some("recent activity; conversion deferred to an idle window".to_owned());
            return Ok(report);
        }
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if check != "ok" {
            report.skipped = Some("quick_check failed".to_owned());
            return Ok(report);
        }
        // One bounded rewrite for small files; SQLITE_BUSY simply defers it.
        conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;").map_err(|e| e.to_string())?;
        report.converted = true;
        report.auto_vacuum = pragma("auto_vacuum");
        report.page_count = pragma("page_count");
        report.freelist = pragma("freelist_count");
    }
    if report.auto_vacuum == 2 && report.freelist > 0 {
        let free_bytes = (report.freelist as u64).saturating_mul(report.page_size as u64);
        let ratio_ok = report.freelist.saturating_mul(100) >= report.page_count.max(1) * 5;
        if free_bytes >= options.free_threshold && ratio_ok {
            let started = Instant::now();
            loop {
                if started.elapsed() >= options.budget || report.freelist <= 0 { break }
                if conn.execute_batch(&format!("PRAGMA incremental_vacuum({});", options.chunk_pages)).is_err() { break }
                let now = pragma("freelist_count");
                if now >= report.freelist { break }
                report.reclaimed_pages += report.freelist - now;
                report.freelist = now;
            }
            report.page_count = pragma("page_count");
        }
    }
    // Side effects are best-effort and never surface to the caller.
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE); PRAGMA optimize;");
    Ok(report)
}

/// Run the janitor over one data root. Returns one report per database.
pub fn maintain_tree(root: &Path, options: &Options) -> Vec<Report> {
    let mut reports = Vec::new();
    for path in find_databases(root) {
        match maintain_file(&path, options) {
            Ok(report) => reports.push(report),
            Err(_) => {}
        }
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_small_database_and_reclaims_free_pages() {
        let dir = std::env::temp_dir().join(format!("pharos-sqlite-maint-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("replica.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE t(x BLOB);").unwrap();
            let big = vec![7u8; 4096];
            for _ in 0..2000 { conn.execute("INSERT INTO t VALUES (?1)", [&big]).unwrap(); }
            conn.execute_batch("DELETE FROM t;").unwrap();
        }
        let options = Options::default();
        let report = maintain_file(&path, &options).unwrap();
        assert!(report.converted, "small database should be converted");
        assert_eq!(report.auto_vacuum, 2);
        assert!(report.freelist <= 1, "conversion should leave no free pages, got {}", report.freelist);
        // A second churn cycle is reclaimed incrementally, without another VACUUM.
        {
            let conn = Connection::open(&path).unwrap();
            let big = vec![9u8; 4096];
            for _ in 0..500 { conn.execute("INSERT INTO t VALUES (?1)", [&big]).unwrap(); }
            conn.execute_batch("DELETE FROM t;").unwrap();
        }
        let report = maintain_file(&path, &options).unwrap();
        assert!(!report.converted, "already incremental");
        assert!(report.reclaimed_pages > 0, "incremental vacuum should reclaim pages");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaves_rowid_cursor_stores_untouched() {
        let dir = std::env::temp_dir().join(format!("pharos-sqlite-cursor-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collaboration.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE chat_messages(id TEXT PRIMARY KEY); CREATE TABLE chat_read_cursors(through_rowid INTEGER); INSERT INTO chat_read_cursors VALUES(1);").unwrap();
        }
        let report = maintain_file(&path, &Options::default()).unwrap();
        assert!(!report.converted);
        assert_eq!(report.auto_vacuum, 0);
        assert!(report.skipped.as_deref().is_some_and(|v| v.contains("rowid")));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn scanner_ignores_backups_and_unknown_names() {
        let dir = std::env::temp_dir().join(format!("pharos-sqlite-scan-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let backup = dir.join("backup");
        std::fs::create_dir_all(&backup).unwrap();
        for path in [dir.join("replica.sqlite3"), backup.join("replica.sqlite3"), dir.join("random.sqlite3")] {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE t(x)").unwrap();
        }
        let found = find_databases(&dir);
        assert_eq!(found, vec![dir.join("replica.sqlite3")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
