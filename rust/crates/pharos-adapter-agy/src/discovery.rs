//! Read-only Antigravity conversation discovery.
//!
//! The Antigravity CLI and IDE keep their conversation catalog in a SQLite
//! `conversation_summaries.db` rather than loose JSON/JSONL files. This module
//! owns that provider-specific parsing and returns neutral rows; the Node/core
//! stays responsible for caching, aggregation, authorization and the session
//! record it builds from them.
//!
//! It never mutates the database and never resumes or attaches a conversation.

use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Antigravity conversation catalogs, relative to the user's home. The core
/// walk uses these paths but the provider owns them.
pub const SUMMARY_DATABASE_PATHS: &[&str] = &[
    ".gemini/antigravity-cli/conversation_summaries.db",
    ".gemini/antigravity/conversation_summaries.db",
];

/// Provider-owned discovery layout for Antigravity's conversation files.
pub fn discovery_spec() -> pharos_agent_session::DiscoverySourceSpec {
    pharos_agent_session::DiscoverySourceSpec {
        agent: "agy",
        rel_dirs: &[
            ".gemini/antigravity/conversations",
            ".gemini/antigravity-cli/conversations",
        ],
        extensions: &["jsonl", "json"],
        max_depth: 3,
        env_dir: None,
        path_filter: None,
    }
}

/// Display-only resume command for a discovered Antigravity conversation.
/// The core trims/validates the id and never routes Gemini here.
pub fn resume_command(native_id: &str) -> String {
    format!("agy --conversation {native_id}")
}

/// One top-level Antigravity conversation, as read from its catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgyDiscoveredSession {
    pub native_id: String,
    pub cwd: String,
    pub title: String,
    pub updated_at: String,
    pub source_path: String,
    /// Provider step count, reused by the core as the row's size.
    pub size: u64,
    pub mtime: i64,
    pub parse_offset: u64,
}

/// Reads active top-level conversations from `conversation_summaries.db`
/// without mutating it. A missing file is an empty catalog, not an error.
pub fn read_conversation_summaries(
    db_path: &Path,
) -> Result<Vec<AgyDiscoveredSession>, String> {
    if !db_path.is_file() {
        return Ok(Vec::new());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).map_err(|error| {
        format!(
            "open agy conversation_summaries db {}: {error}",
            db_path.display()
        )
    })?;
    let mut stmt = conn
        .prepare(
            "SELECT conversation_id, title, preview, step_count, last_modified_time, workspace_uris \
             FROM conversation_summaries \
             WHERE COALESCE(killed, 0) = 0 AND COALESCE(nesting_depth, 0) = 0 \
             ORDER BY last_modified_time DESC \
             LIMIT 500",
        )
        .map_err(|error| {
            format!(
                "query agy conversation_summaries db {}: {error}",
                db_path.display()
            )
        })?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3).unwrap_or(0),
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(|error| {
            format!(
                "iterate agy conversation_summaries db {}: {error}",
                db_path.display()
            )
        })?;

    let mut records = Vec::new();
    for item in rows {
        let (conv_id_raw, title_raw, preview_raw, step_count, modified_raw, workspace_uris_raw) =
            item.map_err(|error| format!("decode agy conversation_summaries row: {error}"))?;
        let native_id = conv_id_raw.trim().to_owned();
        if native_id.is_empty() {
            continue;
        }
        let updated_at = normalize_timestamp(&modified_raw);
        let mtime = OffsetDateTime::parse(&updated_at, &Rfc3339)
            .map(|dt| dt.unix_timestamp())
            .unwrap_or(0);
        let title = {
            let trimmed_title = title_raw.trim();
            if !trimmed_title.is_empty() {
                truncate_single_line(trimmed_title, 100)
            } else {
                let preview = truncate_single_line(&preview_raw, 80);
                if !preview.is_empty() {
                    preview
                } else {
                    let short: String = native_id.chars().take(8).collect();
                    format!("agy · {short}")
                }
            }
        };
        let cwd = parse_workspace_uri(&workspace_uris_raw);
        let steps = step_count.max(0) as u64;
        records.push(AgyDiscoveredSession {
            native_id: native_id.clone(),
            cwd,
            title,
            updated_at,
            source_path: format!("{}#{native_id}", db_path.display()),
            size: steps,
            mtime,
            parse_offset: steps,
        });
    }
    Ok(records)
}

fn normalize_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return rfc3339_now();
    }
    if let Some((date, rest)) = trimmed.split_once(' ') {
        let mut formatted = format!("{date}T{rest}");
        if formatted.ends_with("+00:00") {
            formatted.truncate(formatted.len() - "+00:00".len());
            formatted.push('Z');
        }
        return formatted;
    }
    trimmed.to_owned()
}

fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn parse_workspace_uri(raw: &str) -> String {
    let Ok(uris) = serde_json::from_str::<Vec<String>>(raw) else {
        return String::new();
    };
    uris.into_iter()
        .map(|entry| entry.trim().to_owned())
        .find(|entry| !entry.is_empty())
        .map(|uri| {
            uri.strip_prefix("file://localhost")
                .or_else(|| uri.strip_prefix("file://"))
                .unwrap_or(&uri)
                .to_owned()
        })
        .unwrap_or_default()
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let first_line = raw.lines().next().unwrap_or(raw).trim();
    if first_line.chars().count() <= max_chars {
        return first_line.to_owned();
    }
    let truncated: String = first_line
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    format!("{truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_extracts_top_level_rows() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("conversation_summaries.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                title TEXT NOT NULL DEFAULT '',
                preview TEXT NOT NULL DEFAULT '',
                step_count INTEGER NOT NULL DEFAULT 0,
                last_modified_time DATETIME NOT NULL,
                workspace_uris TEXT NOT NULL,
                nesting_depth INTEGER NOT NULL DEFAULT 0,
                killed NUMERIC NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, nesting_depth, killed)
             VALUES ('conv-1', '', 'First line preview\nSecond line', 7, '2026-11-15 09:15:11.579143+00:00', '[\"file:///tmp/ws\"]', 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, nesting_depth, killed)
             VALUES ('sub-1', 'Subagent', '', 2, '2026-11-15 09:16:00+00:00', '[]', 1, 0)",
            [],
        )
        .unwrap();
        drop(conn);

        let rows = read_conversation_summaries(&db_path).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].native_id, "conv-1");
        assert_eq!(rows[0].title, "First line preview");
        assert_eq!(rows[0].cwd, "/tmp/ws");
        assert_eq!(rows[0].updated_at, "2026-11-15T09:15:11.579143Z");
        assert_eq!(rows[0].size, 7);
        assert_eq!(
            rows[0].source_path,
            format!("{}#conv-1", db_path.display())
        );
    }

    #[test]
    fn resume_command_renders_the_existing_string() {
        assert_eq!(resume_command("native-1"), "agy --conversation native-1");
    }

    #[test]
    fn catalog_paths_are_provider_owned() {
        assert_eq!(SUMMARY_DATABASE_PATHS.len(), 2);
        assert!(SUMMARY_DATABASE_PATHS.iter().all(|path| path.ends_with("conversation_summaries.db")));
    }

    #[test]
    fn agy_layout_is_unchanged() {
        let spec = discovery_spec();
        assert_eq!(spec.agent, "agy");
        assert_eq!(spec.rel_dirs, [
            ".gemini/antigravity/conversations",
            ".gemini/antigravity-cli/conversations",
        ].as_slice());
        assert_eq!(spec.extensions, ["jsonl", "json"].as_slice());
        assert_eq!(spec.max_depth, 3);
    }

    #[test]
    fn a_missing_catalog_is_empty_not_an_error() {
        let dir = tempfile::TempDir::new().unwrap();
        assert!(read_conversation_summaries(&dir.path().join("absent.db"))
            .unwrap()
            .is_empty());
    }
}
