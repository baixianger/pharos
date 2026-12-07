//! Bounded, read-only main-chain history from a Claude CLI transcript.
use pharos_api::{CanonicalTurn, TurnPart, TurnStatus};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_LINE: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
struct Snapshot {
    key: String,
    turns: Vec<CanonicalTurn>,
}
fn file_identity(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    }
    #[cfg(not(unix))]
    {
        format!("{}:{:?}", meta.len(), meta.modified().ok())
    }
}
static CACHE: OnceLock<Mutex<Option<Snapshot>>> = OnceLock::new();

pub fn page(
    source: &Path,
    native: &str,
    cwd: &str,
    session: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    let home = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))
        .ok_or("Claude home unavailable")?;
    page_in(&home, source, native, cwd, session, cursor, limit)
}
fn page_in(
    home: &Path,
    source: &Path,
    native: &str,
    cwd: &str,
    session: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    uuid::Uuid::parse_str(native).map_err(|_| "Claude session identity invalid")?;
    let projects = home
        .join("projects")
        .canonicalize()
        .map_err(|_| "Claude projects unavailable")?;
    let source = source
        .canonicalize()
        .map_err(|_| "Claude history unavailable")?;
    if !source.starts_with(&projects)
        || source.parent().and_then(Path::parent) != Some(projects.as_path())
        || source.file_name().and_then(|s| s.to_str()) != Some(format!("{native}.jsonl").as_str())
    {
        return Err("Claude history source mismatch");
    }
    let cwd = Path::new(cwd)
        .canonicalize()
        .map_err(|_| "Claude workspace unavailable")?;
    let metadata = fs::metadata(&source).map_err(|_| "Claude history unavailable")?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err("Claude history exceeds safe read limit");
    }
    let modified = metadata
        .modified()
        .map_err(|_| "Claude history timestamp unavailable")?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "Claude history timestamp invalid")?
        .as_nanos();
    let key = hex::encode(Sha256::digest(
        format!(
            "{}\0{}\0{}\0{}\0{}\0{}",
            source.display(),
            native,
            cwd.display(),
            session,
            file_identity(&metadata),
            modified
        )
        .as_bytes(),
    ));
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache
        .lock()
        .map_err(|_| "Claude history cache unavailable")?;
    if guard.as_ref().is_none_or(|v| v.key != key) {
        let turns = scan(&source, native, &cwd, session)?;
        let after = fs::metadata(&source).map_err(|_| "Claude history changed")?;
        if file_identity(&after) != file_identity(&metadata) {
            return Err("Claude history changed during read");
        }
        *guard = Some(Snapshot {
            key: key.clone(),
            turns,
        });
    }
    let turns = &guard.as_ref().ok_or("Claude history unavailable")?.turns;
    let end = match cursor {
        None => turns.len(),
        Some(c) => {
            let (snapshot, index) = c.split_once(':').ok_or("Invalid Claude history cursor")?;
            if snapshot != key {
                return Err("Claude history changed; refresh from latest");
            }
            let n = index
                .parse::<usize>()
                .map_err(|_| "Invalid Claude history cursor")?;
            if n == 0 || n > turns.len() {
                return Err("Invalid Claude history cursor");
            }
            n
        }
    };
    let start = end.saturating_sub(limit);
    Ok((
        turns[start..end].to_vec(),
        (start > 0).then(|| format!("{key}:{start}")),
    ))
}
fn scan(
    path: &Path,
    native: &str,
    cwd: &Path,
    session: &str,
) -> Result<Vec<CanonicalTurn>, &'static str> {
    let file = fs::File::open(path).map_err(|_| "Claude history unavailable")?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut entries = Vec::<Value>::new();
    let mut verified_id = false;
    let mut verified_cwd = false;
    let mut total = 0u64;
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| "Claude history read failed")?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or("Claude history exceeds safe read limit")?;
        if total > MAX_FILE {
            return Err("Claude history exceeds safe read limit");
        }
        if n as u64 > MAX_LINE {
            return Err("Claude history line exceeds safe limit");
        }
        let v: Value = serde_json::from_slice(&line).map_err(|_| "Claude history malformed")?;
        if let Some(id) = v.get("sessionId").and_then(Value::as_str) {
            if id != native {
                return Err("Claude transcript identity mismatch");
            }
            verified_id = true;
        }
        // The first recorded workspace binds this transcript to discovery.
        // Later cwd values are per-message working directories and can change
        // during the same Claude conversation.
        if !verified_cwd && let Some(dir) = v.get("cwd").and_then(Value::as_str) {
            if Path::new(dir).canonicalize().ok().as_deref() != Some(cwd) {
                return Err("Claude transcript workspace mismatch");
            }
            verified_cwd = true;
        }
        if v.get("uuid").and_then(Value::as_str).is_some()
            && v.get("isSidechain") != Some(&Value::Bool(true))
        {
            entries.push(v);
        }
        if entries.len() > MAX_ENTRIES {
            return Err("Claude history exceeds safe entry limit");
        }
    }
    if !verified_id || !verified_cwd {
        return Err("Claude transcript provenance unavailable");
    }
    let mut by_id = HashMap::new();
    let mut children = HashSet::new();
    for (i, v) in entries.iter().enumerate() {
        let id = v["uuid"]
            .as_str()
            .ok_or("Claude history identity missing")?;
        if by_id.insert(id, i).is_some() {
            return Err("Claude history duplicate identity");
        }
        if let Some(parent) = v["parentUuid"].as_str() {
            children.insert(parent);
        }
    }
    // Anthropic SDK selects terminal nodes, walks through trailing non-message
    // records to their nearest message, and prefers the latest main leaf by
    // file position. It intentionally does not follow logicalParentUuid.
    let mut leaves = Vec::new();
    let mut traversal_steps = 0usize;
    for (i, terminal) in entries.iter().enumerate() {
        if children.contains(terminal["uuid"].as_str().unwrap_or("")) {
            continue;
        }
        let mut current = Some(i);
        let mut visited = HashSet::new();
        while let Some(index) = current {
            traversal_steps += 1;
            if traversal_steps > entries.len().saturating_mul(8).saturating_add(1000) {
                return Err("Claude history branch traversal exceeds safe limit");
            }
            let item = &entries[index];
            let id = item["uuid"]
                .as_str()
                .ok_or("Claude history identity missing")?;
            if !visited.insert(id) {
                return Err("Claude history cycle");
            }
            if matches!(item["type"].as_str(), Some("user" | "assistant"))
                && item["isMeta"] != true
                && item
                    .get("teamName")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                leaves.push(index);
                break;
            }
            current = match item["parentUuid"].as_str() {
                Some(p) => Some(*by_id.get(p).ok_or("Claude history parent unavailable")?),
                None => None,
            };
        }
    }
    let leaf = leaves.into_iter().max();
    if leaf.is_none() && !entries.is_empty() {
        return Err("Claude history has no main leaf");
    }
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut current = leaf;
    while let Some(i) = current {
        let v = &entries[i];
        if matches!(v["type"].as_str(), Some("user" | "assistant"))
            && v.get("teamName")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        {
            return Err("Claude team history is unavailable");
        }
        let id = v["uuid"]
            .as_str()
            .ok_or("Claude history identity missing")?;
        if !seen.insert(id) {
            return Err("Claude history cycle");
        }
        chain.push(i);
        current = match v["parentUuid"].as_str() {
            Some(p) => Some(*by_id.get(p).ok_or("Claude history parent unavailable")?),
            None => None,
        };
    }
    chain.reverse();
    let mut turns: Vec<CanonicalTurn> = Vec::new();
    let mut calls: HashMap<String, usize> = HashMap::new();
    for i in chain {
        let v = &entries[i];
        if v["isMeta"] == true {
            continue;
        }
        let role = match v["type"].as_str() {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let mut parts = Vec::new();
        // Tool results are user records but belong to the preceding exact call,
        // not to a synthetic human turn.
        if role == "user" {
            if let Some(blocks) = v["message"]["content"].as_array() {
                for block in blocks.iter().filter(|b| b["type"] == "tool_result") {
                    if let Some(id) = block["tool_use_id"].as_str() {
                        if let Some(turn) = calls.get(id).and_then(|index| turns.get_mut(*index)) {
                            super::project_message(&mut turn.parts, &serde_json::json!({"content":[block]}), true);
                        }
                    }
                }
            }
            super::project_message(&mut parts, &v["message"], true);
        } else {
            super::project_message(&mut parts, &v["message"], false);
        }
        if parts.is_empty() { continue; }
        for part in &parts { if let TurnPart::ToolCall { call_id, .. } = part { calls.insert(call_id.clone(), turns.len()); } }
        turns.push(CanonicalTurn {
            turn_id: v["uuid"].as_str().unwrap_or("").into(),
            session_id: session.into(),
            turn_number: 0,
            status: TurnStatus::Unknown,
            created_at: v["timestamp"].as_str().unwrap_or("").into(),
            completed_at: None,
            assistant_text: vec![],
            parts,
        });
    }
    Ok(turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        let cwd = d.path().join("workspace");
        fs::create_dir_all(home.join("projects/test-project")).unwrap();
        fs::create_dir(&cwd).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let file = home
            .join("projects/test-project")
            .join(format!("{id}.jsonl"));
        (d, home, file, id)
    }
    fn record(id: &str, parent: Option<&str>, typ: &str, session: &str, cwd: &Path) -> String {
        serde_json::json!({"uuid":id,"parentUuid":parent,"type":typ,"sessionId":session,"cwd":cwd,"message":{"role":typ,"content":[{"type":"text","text":id}]}}).to_string()
    }
    #[test]
    fn tool_results_stay_with_exact_call_across_pages_without_fake_user_turn() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let mut f = fs::File::create(&file).unwrap();
        writeln!(f, "{}", record("u", None, "user", &id, &cwd)).unwrap();
        let mut assistant: Value = serde_json::from_str(&record("a", Some("u"), "assistant", &id, &cwd)).unwrap();
        assistant["message"]["content"] = serde_json::json!([{ "type":"tool_use", "id":"one", "name":"Read", "input":{} }, { "type":"tool_use", "id":"two", "name":"Bash", "input":{} }]);
        writeln!(f, "{assistant}").unwrap();
        let mut result: Value = serde_json::from_str(&record("r", Some("a"), "user", &id, &cwd)).unwrap();
        result["message"]["content"] = serde_json::json!([{ "type":"tool_result", "tool_use_id":"two", "is_error":true, "content":"failed" }, { "type":"tool_result", "tool_use_id":"one", "content":"ok" }]);
        writeln!(f, "{result}").unwrap();
        writeln!(f, "{}", record("final", Some("r"), "assistant", &id, &cwd)).unwrap();
        let (latest, cursor) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 1).unwrap();
        assert_eq!(latest[0].turn_id, "final");
        let (old, _) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", cursor.as_deref(), 1).unwrap();
        assert_eq!(old[0].turn_id, "a");
        assert!(matches!(&old[0].parts[0], TurnPart::ToolCall { status: pharos_api::ToolCallStatus::Completed, output: Some(text), .. } if text == "ok"));
        assert!(matches!(&old[0].parts[1], TurnPart::ToolCall { status: pharos_api::ToolCallStatus::Failed, error: Some(text), .. } if text == "failed"));
    }
    #[test]
    fn pages_follow_latest_branch_and_reject_foreign_source() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let mut f = fs::File::create(&file).unwrap();
        for (u, p, t) in [
            ("u1", None, "user"),
            ("a1", Some("u1"), "assistant"),
            ("orphan", Some("a1"), "user"),
            ("u2", Some("a1"), "user"),
            ("a2", Some("u2"), "assistant"),
        ] {
            writeln!(f, "{}", record(u, p, t, &id, &cwd)).unwrap();
        }
        let (new, cursor) =
            page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 2).unwrap();
        assert_eq!(
            new.iter().map(|t| t.turn_id.as_str()).collect::<Vec<_>>(),
            ["u2", "a2"]
        );
        let (old, next) = page_in(
            &home,
            &file,
            &id,
            cwd.to_str().unwrap(),
            "s",
            cursor.as_deref(),
            2,
        )
        .unwrap();
        assert_eq!(
            old.iter().map(|t| t.turn_id.as_str()).collect::<Vec<_>>(),
            ["u1", "a1"]
        );
        assert!(next.is_none());
        assert!(
            page_in(
                &home,
                &file,
                &uuid::Uuid::new_v4().to_string(),
                cwd.to_str().unwrap(),
                "s",
                None,
                2
            )
            .is_err()
        );
        let other = d.path().join("elsewhere");
        fs::create_dir(&other).unwrap();
        assert!(page_in(&home, &file, &id, other.to_str().unwrap(), "s", None, 2).is_err());
        writeln!(f, "{}", record("a3", Some("a2"), "assistant", &id, &cwd)).unwrap();
        f.flush().unwrap();
        assert!(
            page_in(
                &home,
                &file,
                &id,
                cwd.to_str().unwrap(),
                "s",
                cursor.as_deref(),
                2
            )
            .is_err()
        );
    }
    #[test]
    fn broken_chain_and_foreign_record_are_rejected_sidechain_is_excluded() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let mut f = fs::File::create(&file).unwrap();
        writeln!(f, "{}", record("u1", None, "user", &id, &cwd)).unwrap();
        let mut side: Value =
            serde_json::from_str(&record("side", Some("u1"), "assistant", &id, &cwd)).unwrap();
        side["isSidechain"] = true.into();
        writeln!(f, "{side}").unwrap();
        writeln!(f, "{}", record("a1", Some("u1"), "assistant", &id, &cwd)).unwrap();
        f.flush().unwrap();
        let (page, _) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).unwrap();
        assert_eq!(
            page.iter().map(|t| t.turn_id.as_str()).collect::<Vec<_>>(),
            ["u1", "a1"]
        );
        writeln!(f, "{}", record("bad", Some("missing"), "user", &id, &cwd)).unwrap();
        f.flush().unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
        fs::write(
            &file,
            record("u", None, "user", &uuid::Uuid::new_v4().to_string(), &cwd),
        )
        .unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
        let other = d.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(&file, record("u", None, "user", &id, &other)).unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
    }
    #[test]
    fn later_working_directory_changes_do_not_break_bound_history() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let other = d.path().join("later");
        fs::create_dir(&other).unwrap();
        let first = record("u1", None, "user", &id, &cwd);
        let later = record("a1", Some("u1"), "assistant", &id, &other);
        fs::write(&file, format!("{first}\n{later}\n")).unwrap();
        let (page, _) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).unwrap();
        assert_eq!(
            page.iter().map(|t| t.turn_id.as_str()).collect::<Vec<_>>(),
            ["u1", "a1"]
        );
        assert!(page_in(&home, &file, &id, other.to_str().unwrap(), "s", None, 10).is_err());
    }
    #[test]
    fn forged_source_outside_claude_root_is_rejected() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let external = d.path().join(format!("{id}.jsonl"));
        fs::write(&external, record("u", None, "user", &id, &cwd)).unwrap();
        assert!(page_in(&home, &external, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
        let wrong = home
            .join("projects/test-project")
            .join(format!("{}.jsonl", uuid::Uuid::new_v4()));
        fs::write(&wrong, record("u", None, "user", &id, &cwd)).unwrap();
        assert!(page_in(&home, &wrong, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
        let _ = file;
    }
    #[test]
    #[ignore = "requires explicitly selected private Claude samples"]
    fn real_multi_cwd_samples_readonly() {
        let path = std::env::var("PHAROS_CLAUDE_MULTI_CWD_SAMPLES").unwrap();
        let samples: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let mut ok = 0;
        let mut failed = 0;
        for v in &samples {
            match page(
                Path::new(v["transcript"].as_str().unwrap()),
                v["nativeSessionId"].as_str().unwrap(),
                v["cwd"].as_str().unwrap(),
                "sample",
                None,
                2,
            ) {
                Ok((turns, _)) if !turns.is_empty() => ok += 1,
                Ok(_) => {
                    eprintln!("sample outcome: empty");
                    failed += 1;
                }
                Err(reason) => {
                    eprintln!("sample outcome: {reason}");
                    failed += 1;
                }
            }
        }
        eprintln!(
            "multi-cwd samples: total={} readable={} unavailable={}",
            samples.len(),
            ok,
            failed
        );
        assert!(!samples.is_empty());
        assert!(ok > 0);
    }
    #[test]
    fn team_message_ancestor_fails_closed() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let mut ancestor: Value =
            serde_json::from_str(&record("team", None, "user", &id, &cwd)).unwrap();
        ancestor["teamName"] = "other-team".into();
        let main = record("main", Some("team"), "assistant", &id, &cwd);
        fs::write(&file, format!("{ancestor}\n{main}\n")).unwrap();
        assert_eq!(
            page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).unwrap_err(),
            "Claude team history is unavailable"
        );
    }
    #[test]
    fn metadata_tail_and_compaction_preserve_latest_main_text() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let mut f = fs::File::create(&file).unwrap();
        for (u, p, t) in [
            ("old", None, "user"),
            ("old-answer", Some("old"), "assistant"),
            ("compact", None, "system"),
            ("summary", Some("compact"), "user"),
            ("answer", Some("summary"), "assistant"),
            ("tail", Some("answer"), "system"),
        ] {
            let mut v: Value = serde_json::from_str(&record(u, p, t, &id, &cwd)).unwrap();
            if u == "compact" {
                v["logicalParentUuid"] = "old-answer".into();
            }
            writeln!(f, "{v}").unwrap();
        }
        let mut meta: Value =
            serde_json::from_str(&record("meta", Some("tail"), "user", &id, &cwd)).unwrap();
        meta["isMeta"] = true.into();
        writeln!(f, "{meta}").unwrap();
        f.flush().unwrap();
        let (page, _) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).unwrap();
        assert_eq!(
            page.iter().map(|t| t.turn_id.as_str()).collect::<Vec<_>>(),
            ["summary", "answer"]
        );
    }
    #[cfg(unix)]
    #[test]
    fn replacing_same_size_transcript_invalidates_old_cursor() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        let a = record("u1", None, "user", &id, &cwd);
        let b = record("a1", Some("u1"), "assistant", &id, &cwd);
        fs::write(&file, format!("{a}\n{b}\n")).unwrap();
        let (_, cursor) = page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 1).unwrap();
        let replacement = file.with_extension("replacement");
        fs::write(&replacement, format!("{a}\n{b}\n")).unwrap();
        assert!(
            std::process::Command::new("touch")
                .arg("-r")
                .arg(&file)
                .arg(&replacement)
                .status()
                .unwrap()
                .success()
        );
        fs::rename(replacement, &file).unwrap();
        assert!(
            page_in(
                &home,
                &file,
                &id,
                cwd.to_str().unwrap(),
                "s",
                cursor.as_deref(),
                1
            )
            .is_err()
        );
    }
    #[test]
    fn long_line_and_cycle_are_rejected() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        fs::write(&file, vec![b'x'; MAX_LINE as usize + 1]).unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
        let a = record("a", Some("b"), "user", &id, &cwd);
        let b = record("b", Some("a"), "assistant", &id, &cwd);
        fs::write(&file, format!("{a}\n{b}\n")).unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 10).is_err());
    }
    #[test]
    #[ignore = "requires explicitly selected local Claude test session"]
    fn real_local_test_history_readonly() {
        let file = std::env::var("PHAROS_CLAUDE_TEST_CANDIDATE").unwrap();
        let v: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        let (page, _) = page(
            Path::new(v["transcript"].as_str().unwrap()),
            v["nativeSessionId"].as_str().unwrap(),
            v["cwd"].as_str().unwrap(),
            "test-session",
            None,
            100,
        )
        .unwrap();
        assert!(page.iter().any(|t| {
            t.parts
                .iter()
                .any(|p| matches!(p, TurnPart::UserText { .. }))
        }));
        assert!(
            page.iter()
                .any(|t| t.parts.iter().any(|p| matches!(p, TurnPart::Text { .. })))
        );
        eprintln!("local Claude test history: {} text records", page.len());
    }
    #[test]
    fn malformed_and_oversized_history_fail_closed() {
        let (d, home, file, id) = fixture();
        let cwd = d.path().join("workspace");
        fs::write(&file, b"{broken}\n").unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 2).is_err());
        let f = fs::File::create(&file).unwrap();
        f.set_len(MAX_FILE + 1).unwrap();
        assert!(page_in(&home, &file, &id, cwd.to_str().unwrap(), "s", None, 2).is_err());
    }
}
