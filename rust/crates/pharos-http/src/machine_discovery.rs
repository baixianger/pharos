//! Read-only incremental session discovery and per-machine platform usage
//! collection (P10 / P11, D0–D8).
//!
//! Architecture & safety guarantees:
//! - Never recursively scans all of `$HOME`; inspects only bounded known agent
//!   session stores (`~/.codex/sessions`, `~/.claude/projects`, `~/.dsh/sessions`,
//!   `~/.cursor/{chats,acp-sessions,sessions,projects/*/agent-transcripts}`,
//!   `~/.gemini/antigravity/conversations`,
//!   `~/.local/share/opencode/sessions`, or an explicit test `discovery_root`).
//! - Never modifies, creates, or deletes vendor files (pure read-only `File::open`).
//! - Uses SQLite `discovered_sessions` `(path, size, mtime)` cache for zero-read
//!   incremental skips on unchanged files.
//! - "Unreadable ≠ empty": if a known session root directory exists (or a
//!   subdirectory cannot be opened), records that provider in `stale_providers`.
//! - Never reads or transmits raw credentials, API keys, cookies, or secrets.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use pharos_api::{
    AgentPresence, HostDescriptor, MachineObservation, MachineProviderUsage,
    MachineSessionsResponse, MachineSystemMetrics, MachineUsageSnapshot, SessionActivityStatus,
    SessionSummary,
};
use pharos_session::{DiscoveredSessionRecord, LifecycleStore};
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const HEAD_SLICE_BYTES: usize = 16 * 1024;
const TAIL_SLICE_BYTES: usize = 16 * 1024;
const MAX_TITLE_CHARS: usize = 96;

#[derive(Debug, Clone, Copy)]
struct DiscoverySourceSpec {
    agent: &'static str,
    rel_dirs: &'static [&'static str],
    extensions: &'static [&'static str],
    max_depth: usize,
}

const DISCOVERY_SPECS: &[DiscoverySourceSpec] = &[
    DiscoverySourceSpec {
        agent: "codex",
        rel_dirs: &[".codex/sessions"],
        extensions: &["jsonl"],
        max_depth: 4,
    },
    DiscoverySourceSpec {
        agent: "claude",
        rel_dirs: &[".claude/projects"],
        extensions: &["jsonl"],
        max_depth: 3,
    },
    DiscoverySourceSpec {
        agent: "dsh",
        rel_dirs: &[".dsh/sessions"],
        extensions: &["jsonl", "json"],
        max_depth: 3,
    },
    DiscoverySourceSpec {
        agent: "cursor-acp",
        // CLI chats + ACP sessions + IDE transcripts (see docs/research/vendor-integration/cursor.md).
        // `.cursor/sessions` kept for older layouts; identity often lives in the parent UUID dir name.
        rel_dirs: &[
            ".cursor/sessions",
            ".cursor/chats",
            ".cursor/acp-sessions",
            ".cursor/projects",
        ],
        extensions: &["jsonl", "json"],
        max_depth: 4,
    },
    DiscoverySourceSpec {
        agent: "agy",
        rel_dirs: &[
            ".gemini/antigravity/conversations",
            ".gemini/antigravity-cli/conversations",
        ],
        extensions: &["jsonl", "json"],
        max_depth: 3,
    },
    DiscoverySourceSpec {
        agent: "opencode",
        rel_dirs: &[
            ".local/share/opencode/sessions",
            ".local/share/opencode/storage/session",
        ],
        extensions: &["json", "jsonl"],
        max_depth: 3,
    },
];

#[derive(Debug, Default, Clone)]
pub struct DiscoveryScanResult {
    pub records: Vec<DiscoveredSessionRecord>,
    pub stale_providers: Vec<String>,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub observation: Option<MachineObservation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalUsageOverrideFile {
    #[serde(default)]
    sampled_at: Option<String>,
    #[serde(default)]
    providers: Vec<MachineProviderUsage>,
    #[serde(default)]
    system_metrics: Option<MachineSystemMetrics>,
}

/// CLI resume command for a discovered vendor session (P10).
pub fn resume_command_for(agent: &str, native_id: &str) -> Option<String> {
    let trimmed = native_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    match agent.to_ascii_lowercase().as_str() {
        "codex" => Some(format!("codex resume {trimmed}")),
        "claude" | "claude-code" => Some(format!("claude --resume {trimmed}")),
        "dsh" => Some(format!("dsh --resume {trimmed}")),
        "cursor" | "cursor-acp" | "cursor-cli" => Some(format!("agent --resume {trimmed}")),
        "agy" | "antigravity" => {
            Some(format!("agy --conversation {trimmed}"))
        }
        "opencode" => Some(format!("opencode --session {trimmed}")),
        _ => None,
    }
}

/// Scan bounded known agent session directories under `root` (or `home_dir` + env
/// overrides when `custom_root` is `None`), using `store` for incremental
/// `(path, size, mtime)` caching and tombstone filtering.
pub fn scan_local_sessions(
    machine_id: &str,
    custom_root: Option<&Path>,
    store: &LifecycleStore,
) -> DiscoveryScanResult {
    let mut result = DiscoveryScanResult::default();
    let cached_result = store.list_discovered_sessions(Some(machine_id));
    let cache_unavailable = cached_result.is_err();
    let cached_by_path: HashMap<String, DiscoveredSessionRecord> = cached_result
        .unwrap_or_default()
        .into_iter()
        .map(|rec| (rec.source_path.clone(), rec))
        .collect();

    let base_root = custom_root
        .map(Path::to_path_buf)
        .unwrap_or_else(default_home_dir);

    let mut seen_paths = HashSet::new();
    let mut stale_set = HashSet::new();
    if cache_unavailable {
        stale_set.extend(DISCOVERY_SPECS.iter().map(|spec| spec.agent.to_string()));
    }

    for spec in DISCOVERY_SPECS {
        let dirs = candidate_dirs_for_spec(spec, &base_root, custom_root.is_none());
        let mut files = Vec::new();
        for dir in dirs {
            match fs::symlink_metadata(&dir) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    stale_set.insert(spec.agent.to_string());
                    continue;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    stale_set.insert(spec.agent.to_string());
                    continue;
                }
            }
            if !collect_files_bounded(&dir, spec.extensions, 0, spec.max_depth, &mut files) {
                stale_set.insert(spec.agent.to_string());
            }
        }
        if spec.agent == "cursor-acp" {
            files.retain(|path| keep_cursor_discovery_path(path));
        }

        for path in files {
            let path_str = path.display().to_string();
            if !seen_paths.insert(path_str.clone()) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                stale_set.insert(spec.agent.to_string());
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let size = meta.len();
            let mtime = modified_unix_secs(&meta);

            if let Some(cached) = cached_by_path.get(&path_str)
                && cached.size == size
                && cached.mtime == mtime
            {
                result.cache_hits += 1;
                result.records.push(cached.clone());
                continue;
            }

            match parse_session_file(spec.agent, machine_id, &path, size, mtime) {
                Ok(parsed) => {
                    if let Err(error) = store.upsert_discovered_session(&parsed) {
                        stale_set.insert(spec.agent.to_string());
                        tracing::warn!(?error, path = %path_str, "failed to cache discovered session");
                    } else {
                        let native_deleted = store.is_deleted(&parsed.native_id).unwrap_or(false);
                        let synthetic_id = format!(
                            "discovered:{}:{}:{}",
                            parsed.agent, machine_id, parsed.native_id
                        );
                        let synth_deleted = store.is_deleted(&synthetic_id).unwrap_or(false);
                        if !native_deleted && !synth_deleted {
                            result.records.push(parsed);
                        }
                    }
                    result.parsed_files += 1;
                }
                Err(_) => {
                    stale_set.insert(spec.agent.to_string());
                }
            }
        }
    }

    result.stale_providers = stale_set.into_iter().collect();
    result.stale_providers.sort();

    // Antigravity (`agy`) CLI and IDE store their conversation catalog in SQLite
    // `conversation_summaries.db` rather than loose JSON/JSONL files.
    let mut seen_agy_ids: HashSet<String> = result
        .records
        .iter()
        .filter(|rec| rec.agent == "agy")
        .map(|rec| rec.native_id.clone())
        .collect();
    for rel_db in [
        ".gemini/antigravity-cli/conversation_summaries.db",
        ".gemini/antigravity/conversation_summaries.db",
    ] {
        let db_path = base_root.join(rel_db);
        if !db_path.is_file() {
            continue;
        }
        match pharos_adapter_agy::discovery::read_conversation_summaries(&db_path) {
            Ok(rows) => {
                for row in rows {
                    if !seen_agy_ids.insert(row.native_id.clone()) {
                        continue;
                    }
                    let parsed = DiscoveredSessionRecord {
                        agent: "agy".to_owned(),
                        machine_id: machine_id.to_owned(),
                        native_id: row.native_id,
                        cwd: row.cwd,
                        title: row.title,
                        model: None,
                        updated_at: row.updated_at,
                        source_path: row.source_path,
                        size: row.size,
                        mtime: row.mtime,
                        parse_offset: row.parse_offset,
                        tokens_used: 0,
                        resume_command: None,
                        resume_command_known: false,
                    };
                    if let Err(error) = store.upsert_discovered_session(&parsed) {
                        tracing::warn!(
                            ?error,
                            path = %parsed.source_path,
                            "failed to cache agy sqlite discovered session"
                        );
                    } else {
                        let native_deleted = store.is_deleted(&parsed.native_id).unwrap_or(false);
                        let synthetic_id = format!(
                            "discovered:{}:{}:{}",
                            parsed.agent, machine_id, parsed.native_id
                        );
                        let synth_deleted = store.is_deleted(&synthetic_id).unwrap_or(false);
                        if !native_deleted && !synth_deleted {
                            result.records.push(parsed);
                        }
                    }
                    result.parsed_files += 1;
                }
            }
            Err(error) => {
                tracing::warn!(?error, path = %db_path.display(), "failed to read agy conversation_summaries.db");
                if !result.stale_providers.iter().any(|p| p == "agy") {
                    result.stale_providers.push("agy".to_string());
                    result.stale_providers.sort();
                }
            }
        }
    }

    // A failed provider read must not erase its last known inventory. A clean
    // missing/deleted file is not resurrected, and tombstones still win.
    for cached in cached_by_path.values() {
        if result.stale_providers.contains(&cached.agent)
            && !result.records.iter().any(|current| {
                current.source_path == cached.source_path
                    || (current.agent == cached.agent && current.native_id == cached.native_id)
            })
        {
            result.records.push(cached.clone());
        }
    }
    result.records.retain(|record| {
        let synthetic_id = format!(
            "discovered:{}:{}:{}",
            record.agent, machine_id, record.native_id
        );
        !store.is_deleted(&record.native_id).unwrap_or(true)
            && !store.is_deleted(&synthetic_id).unwrap_or(true)
    });
    result.records = coalesce_discovered_records(result.records);
    // The logical-session cache must agree with the coalesced result, rather
    // than whichever duplicate vendor file happened to be visited last.
    let stored: HashMap<_, _> = store
        .list_discovered_sessions(Some(machine_id))
        .unwrap_or_default()
        .into_iter()
        .map(|record| ((record.agent.clone(), record.native_id.clone()), record))
        .collect();
    for record in &result.records {
        if stored.get(&(record.agent.clone(), record.native_id.clone())) != Some(record)
            && store.upsert_discovered_session(record).is_err()
            && !result.stale_providers.contains(&record.agent)
        {
            result.stale_providers.push(record.agent.clone());
        }
    }
    result.stale_providers.sort();
    result.records.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.native_id.cmp(&b.native_id))
    });
    result
}

pub(crate) fn coalesce_discovered_records(
    records: Vec<DiscoveredSessionRecord>,
) -> Vec<DiscoveredSessionRecord> {
    let mut unique: HashMap<(String, String, String), DiscoveredSessionRecord> = HashMap::new();
    for record in records {
        let key = (
            record.machine_id.clone(),
            normalize_agent(&record.agent).to_string(),
            record.native_id.clone(),
        );
        match unique.entry(key) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(record);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let existing = entry.get_mut();
                let tokens = existing.tokens_used.max(record.tokens_used);
                if (record.mtime, record.size, &record.source_path)
                    > (existing.mtime, existing.size, &existing.source_path)
                {
                    *existing = record;
                }
                existing.tokens_used = tokens;
            }
        }
    }
    unique.into_values().collect()
}

fn discovered_resume_command(record: &DiscoveredSessionRecord) -> Option<String> {
    if record.resume_command_known {
        record.resume_command.clone()
    } else {
        resume_command_for(&record.agent, &record.native_id)
    }
}

/// Union-merge live sessions and discovered sessions for `machine_id`, computing
/// `provenance` (`live | discovered | both`), `native_id`, `resume_command`,
/// `model`, `tokens_used`, and `inventory_stale`.
/// Live rows keep a model or token count they already carry, and take those
/// fields from a matched discovered record only when the live row does not know them.
pub fn merge_machine_sessions(
    machine_id: &str,
    live_sessions: Vec<SessionSummary>,
    discovery: DiscoveryScanResult,
) -> MachineSessionsResponse {
    merge_machine_sessions_with_limit(
        machine_id,
        live_sessions,
        discovery,
        Some(pharos_protocol::host_session::MAX_LISTED_SESSIONS),
    )
}

/// Build an owner-local inventory before applying a page boundary. The
/// provider's own discovery limits and observation still apply.
pub(crate) fn merge_owner_machine_sessions(
    machine_id: &str,
    live_sessions: Vec<SessionSummary>,
    discovery: DiscoveryScanResult,
) -> MachineSessionsResponse {
    merge_machine_sessions_with_limit(machine_id, live_sessions, discovery, None)
}

fn merge_machine_sessions_with_limit(
    machine_id: &str,
    live_sessions: Vec<SessionSummary>,
    mut discovery: DiscoveryScanResult,
    limit: Option<usize>,
) -> MachineSessionsResponse {
    discovery.records = coalesce_discovered_records(discovery.records);
    let mut by_native_key: HashMap<(String, String), DiscoveredSessionRecord> = HashMap::new();
    for rec in &discovery.records {
        by_native_key.insert(
            (
                normalize_agent(&rec.agent).to_string(),
                rec.native_id.clone(),
            ),
            rec.clone(),
        );
    }

    let mut matched_keys = HashSet::new();
    let mut merged = Vec::with_capacity(live_sessions.len() + discovery.records.len());
    let any_stale = !discovery.stale_providers.is_empty();

    for mut live in live_sessions {
        let norm_agent = normalize_agent(&live.agent_type).to_string();
        let candidate_id = live
            .native_id
            .clone()
            .unwrap_or_else(|| live.session_id.clone());

        if let Some(rec) = by_native_key.get(&(norm_agent.clone(), candidate_id.clone())) {
            matched_keys.insert((norm_agent, candidate_id));
            live.provenance = Some("both".to_string());
            if live.native_id.is_none() {
                live.native_id = Some(rec.native_id.clone());
            }
            if live.resume_command.is_none() {
                live.resume_command = discovered_resume_command(rec);
            }
            if live.model.is_none() {
                live.model = rec.model.clone();
            }
            if live.tokens_used.is_none() && rec.tokens_used > 0 {
                live.tokens_used = Some(rec.tokens_used);
            }
            if live.workspace_path.is_empty() && !rec.cwd.is_empty() {
                live.workspace_path = rec.cwd.clone();
            }
        } else {
            live.provenance = Some("live".to_string());
            if live.resume_command.is_none() {
                live.resume_command = resume_command_for(&live.agent_type, &candidate_id);
            }
        }
        merged.push(live);
    }

    for rec in discovery.records {
        let key = (
            normalize_agent(&rec.agent).to_string(),
            rec.native_id.clone(),
        );
        if matched_keys.contains(&key) {
            continue;
        }
        let session_id = format!(
            "discovered:{}:{}:{}",
            rec.agent, rec.machine_id, rec.native_id
        );
        let resume_command = discovered_resume_command(&rec);
        merged.push(SessionSummary {
            session_id,
            machine_id: machine_id.to_string(),
            agent_type: rec.agent.clone(),
            workspace_path: if rec.cwd.is_empty() {
                "~".to_string()
            } else {
                rec.cwd.clone()
            },
            title: rec.title.clone(),
            status: SessionActivityStatus::Stopped,
            latest_message_preview: resume_command
                .as_ref()
                .map(|cmd| format!("Discovered · {cmd}"))
                .or_else(|| rec.model.clone()),
            updated_at: rec.updated_at.clone(),
            avatar_seed: rec.native_id.clone(),
            inventory_stale: discovery
                .stale_providers
                .iter()
                .any(|provider| normalize_agent(provider) == normalize_agent(&rec.agent))
                .then_some(true),
            connection_route: Some("discovered".to_string()),
            archived: false,
            archived_at: None,
            provenance: Some("discovered".to_string()),
            native_id: Some(rec.native_id.clone()),
            resume_command,
            model: rec.model.clone(),
            tokens_used: (rec.tokens_used > 0).then_some(rec.tokens_used),
        });
    }

    merged.sort_by_cached_key(|session| {
        (
            std::cmp::Reverse(OffsetDateTime::parse(&session.updated_at, &Rfc3339).ok()),
            session.session_id.clone(),
        )
    });

    // The upstream limit alone does not bound the union with retained cache
    // and live Sessions. Produce a valid, explicitly partial machine payload
    // at the shared wire limit instead of making the entire peer read fail.
    let mut seen = HashSet::new();
    merged.retain(|session| seen.insert(session.session_id.clone()));
    let total_sessions = limit
        .filter(|&limit| merged.len() > limit)
        .map(|_| merged.len());
    let limited = total_sessions.is_some();
    if let Some(limit) = limit {
        merged.truncate(limit);
    }
    let mut observation = discovery.observation.unwrap_or_else(|| MachineObservation {
        status: if any_stale { "partial" } else { "available" }.into(),
        source: "local_bounded_session_scan".into(),
        sampled_at: Some(rfc3339_now()),
        reason: any_stale.then(|| "one_or_more_provider_stores_unreadable".into()),
    });
    if limited {
        // A size limit must never turn an actual reader failure into success.
        if observation.status != "unavailable" {
            if observation.status == "available" {
                observation.status = "partial".into();
            }
            if observation.reason.is_none() {
                observation.reason = Some("machine_session_limit_reached".into());
            }
        }
    }

    MachineSessionsResponse {
        total_sessions,
        observation: Some(observation),
        machine_id: machine_id.to_string(),
        inventory_stale: any_stale,
        stale_providers: discovery.stale_providers,
        sessions: merged,
    }
}

/// Build per-machine platform usage snapshot (`P11`), combining local stat-only
/// presence with observed session/token counts (and optional non-secret
/// `<root>/.pharos/usage.json` local telemetry).
pub fn build_machine_usage(
    descriptor: &HostDescriptor,
    agents: &[AgentPresence],
    machine_sessions: &MachineSessionsResponse,
    discovered_tokens_by_agent: &HashMap<String, u64>,
    custom_root: Option<&Path>,
    override_providers: Option<Vec<MachineProviderUsage>>,
    system_metrics: Option<MachineSystemMetrics>,
) -> MachineUsageSnapshot {
    let now = rfc3339_now();
    let is_local = descriptor.is_this_host && descriptor.reachable;
    let custom_root = custom_root.filter(|_| is_local);
    let override_providers = override_providers.filter(|_| is_local);
    let system_metrics = system_metrics.filter(|_| is_local).map(|mut metrics| {
        let source = metrics
            .observation
            .as_ref()
            .map(|o| o.source.clone())
            .unwrap_or_else(|| "local_os_commands".into());
        annotate_system_metrics(&mut metrics, &source);
        metrics
    });
    let any_stale = system_metrics
        .as_ref()
        .and_then(|metrics| metrics.observation.as_ref())
        .is_some_and(|o| o.status == "stale");
    let observation = Some(MachineObservation {
        status: if !is_local {
            "unavailable"
        } else if any_stale {
            "stale"
        } else {
            "partial"
        }
        .into(),
        source: if is_local {
            "local_host_observations"
        } else {
            "owning_host_transport_unavailable"
        }
        .into(),
        // Aggregate sections have independent sample times; updated_at is only
        // response assembly time, never a replacement for those observations.
        sampled_at: None,
        reason: Some(
            if is_local {
                "session_token_totals_are_partial_not_account_quota"
            } else {
                "remote_owner_not_connected"
            }
            .into(),
        ),
    });
    if let Some(providers) = override_providers {
        return MachineUsageSnapshot {
            observation,
            machine_id: descriptor.host_id.clone(),
            display_name: descriptor.display_name.clone(),
            reachable: descriptor.reachable,
            updated_at: now,
            providers,
            system_metrics,
        };
    }

    if let Some(root) = custom_root {
        let usage_file = root.join(".pharos/usage.json");
        if let Ok(raw) = fs::read_to_string(&usage_file)
            && let Ok(parsed) = serde_json::from_str::<LocalUsageOverrideFile>(&raw)
            && !parsed.providers.is_empty()
        {
            return MachineUsageSnapshot {
                observation,
                machine_id: descriptor.host_id.clone(),
                display_name: descriptor.display_name.clone(),
                reachable: descriptor.reachable,
                updated_at: now,
                providers: parsed
                    .providers
                    .into_iter()
                    .map(|mut provider| {
                        provider.observation = Some(sample_observation(
                            "local_telemetry_file",
                            parsed.sampled_at.as_deref(),
                            true,
                            true,
                        ));
                        if provider
                            .observation
                            .as_ref()
                            .is_some_and(|o| o.status == "unavailable")
                        {
                            provider.windows.clear();
                            provider.tokens_used = None;
                            provider.balance = None;
                            provider.logged_in = None;
                        }
                        provider.windows.retain(valid_imported_quota_window);
                        provider
                    })
                    .collect(),
                system_metrics,
            };
        }
    }

    let mut session_counts: HashMap<String, u32> = HashMap::new();
    for session in &machine_sessions.sessions {
        let norm = normalize_agent(&session.agent_type).to_string();
        *session_counts.entry(norm).or_insert(0) += 1;
    }

    let mut agent_map: HashMap<String, &AgentPresence> = HashMap::new();
    for agent in agents {
        agent_map.insert(normalize_agent(&agent.provider).to_string(), agent);
    }

    let ordered_platforms = [
        ("claude", "Claude"),
        ("codex", "Codex"),
        ("cursor-acp", "Cursor"),
        ("agy", "Antigravity"),
        ("dsh", "dsh"),
        ("opencode", "OpenCode"),
    ];

    let mut providers = Vec::with_capacity(ordered_platforms.len());
    for (id, name) in ordered_platforms {
        let norm = normalize_agent(id);
        let presence = agent_map.get(norm).copied();
        let installed = presence.is_some_and(|a| a.installed);
        let logged_in = presence.is_some_and(|a| a.logged_in);
        let session_count = *session_counts.get(norm).unwrap_or(&0);
        let tokens_used = discovered_tokens_by_agent
            .get(norm)
            .copied()
            .filter(|t| *t > 0);
        let is_stale = machine_sessions
            .stale_providers
            .iter()
            .any(|p| normalize_agent(p) == norm);

        let status = if !descriptor.reachable {
            "unreachable"
        } else if !is_local {
            "unavailable"
        } else if !installed && session_count == 0 {
            "not_installed"
        } else if is_stale {
            "stale"
        } else if !logged_in && (installed || session_count == 0) {
            "not_logged_in"
        } else {
            "connected"
        };

        // Session counts and discovered token totals are not account quotas.
        // Only explicit provider telemetry may supply usage windows.
        let windows = Vec::new();

        providers.push(MachineProviderUsage {
            observation: Some(MachineObservation {
                status: if !descriptor.reachable || !is_local {
                    "unavailable"
                } else if is_stale {
                    "stale"
                } else {
                    "partial"
                }
                .into(),
                source: "discovered_session_totals".into(),
                sampled_at: (is_local && !is_stale).then(|| now.clone()),
                reason: Some("partial_session_tokens_not_account_quota".into()),
            }),
            id: id.to_string(),
            name: name.to_string(),
            provider: Some(id.to_string()),
            quota_kind: None,
            balance: None,
            account_label: None,
            plan: None,
            installed,
            logged_in: Some(logged_in),
            status: status.to_string(),
            windows,
            session_count: Some(session_count),
            tokens_used,
            error: match status {
                "unreachable" => Some(format!("{} is offline", descriptor.display_name)),
                "unavailable" => Some("owning host usage transport unavailable".into()),
                "stale" => Some(
                    machine_sessions
                        .observation
                        .as_ref()
                        .and_then(|o| o.reason.clone())
                        .unwrap_or_else(|| "session store unreadable".into()),
                ),
                _ => None,
            },
        });
    }

    MachineUsageSnapshot {
        observation,
        machine_id: descriptor.host_id.clone(),
        display_name: descriptor.display_name.clone(),
        reachable: descriptor.reachable,
        updated_at: now,
        providers,
        system_metrics,
    }
}

pub(crate) fn valid_imported_quota_window(window: &pharos_api::MachineUsageWindow) -> bool {
    let has_unit = window.unit.as_ref().is_some_and(|s| !s.trim().is_empty());
    if window
        .used_percent
        .is_some_and(|n| !n.is_finite() || !(0.0..=100.0).contains(&n))
        || [window.used_amount, window.limit_amount, window.balance]
            .into_iter()
            .flatten()
            .any(|n| !has_unit || !n.is_finite() || n < 0.0)
        || window.limit_amount == Some(0.0)
        || (window.unlimited == Some(true) && window.used_percent.is_some())
        || window
            .resets_at
            .as_ref()
            .is_some_and(|s| OffsetDateTime::parse(s, &Rfc3339).is_err())
    {
        return false;
    }
    window.used_percent.is_some()
        || window.used_amount.is_some()
        || window.limit_amount.is_some()
        || window.balance.is_some()
        || window.unlimited == Some(true)
        || window.display.as_ref().is_some_and(|s| !s.is_empty())
        || window.resets_at.is_some()
}

fn default_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn candidate_dirs_for_spec(
    spec: &DiscoverySourceSpec,
    base_root: &Path,
    allow_env_overrides: bool,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = spec
        .rel_dirs
        .iter()
        .map(|rel| base_root.join(rel))
        .collect();
    if allow_env_overrides {
        match spec.agent {
            "codex" => {
                if let Some(env_home) = std::env::var_os("CODEX_HOME") {
                    dirs.push(PathBuf::from(env_home).join("sessions"));
                }
            }
            "claude" => {
                if let Some(env_dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
                    dirs.push(PathBuf::from(env_dir).join("projects"));
                }
            }
            "dsh" => {
                if let Some(env_home) = std::env::var_os("DSH_HOME") {
                    dirs.push(PathBuf::from(env_home).join("sessions"));
                }
            }
            _ => {}
        }
    }
    dirs
}

fn collect_files_bounded(
    dir: &Path,
    extensions: &[&str],
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut ok = true;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                ok = false;
                continue;
            }
        };
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            ok = false;
            continue;
        };
        if ft.is_dir() {
            if depth < max_depth
                && !collect_files_bounded(&path, extensions, depth + 1, max_depth, out)
            {
                ok = false;
            }
        } else if ft.is_file() {
            let ext_matches = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                extensions
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(e))
            });
            if ext_matches {
                out.push(path);
            }
        }
    }
    ok
}

fn parse_session_file(
    agent: &str,
    machine_id: &str,
    path: &Path,
    size: u64,
    mtime: i64,
) -> Result<DiscoveredSessionRecord, std::io::Error> {
    let mut file = File::open(path)?;
    let mut head_buf = vec![0u8; HEAD_SLICE_BYTES.min(size as usize)];
    let head_len = file.read(&mut head_buf)?;
    head_buf.truncate(head_len);

    let mut tail_buf = Vec::new();
    if size > HEAD_SLICE_BYTES as u64 {
        let start = size.saturating_sub(TAIL_SLICE_BYTES as u64);
        file.seek(SeekFrom::Start(start))?;
        file.read_to_end(&mut tail_buf)?;
    }

    let head_text = String::from_utf8_lossy(&head_buf);
    let tail_text = String::from_utf8_lossy(&tail_buf);

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();

    let mut native_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut title: Option<String> = None;
    let mut model: Option<String> = None;
    let mut updated_at: Option<String> = None;
    let mut tokens_used: u64 = 0;

    for chunk in [&head_text, &tail_text] {
        // Handle both JSONL (one object per line) and single-object JSON files.
        if let Ok(value) = serde_json::from_str::<Value>(chunk.as_ref()) {
            inspect_json_value(
                &value,
                &mut native_id,
                &mut cwd,
                &mut title,
                &mut model,
                &mut updated_at,
                &mut tokens_used,
            );
            continue;
        }
        for line in chunk.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                inspect_json_value(
                    &value,
                    &mut native_id,
                    &mut cwd,
                    &mut title,
                    &mut model,
                    &mut updated_at,
                    &mut tokens_used,
                );
            }
        }
    }

    let final_native_id = native_id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| parent_dir_uuid(path))
        .or_else(|| uuid_stem(&stem))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "session identity missing from vendor record",
            )
        })?;
    let final_title = title
        .map(|s| truncate_chars(s.trim(), MAX_TITLE_CHARS))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if stem == "meta" {
                format!("{agent} · {final_native_id}")
            } else {
                format!("{agent} · {stem}")
            }
        });
    let final_updated = updated_at
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| unix_secs_to_rfc3339(mtime));

    Ok(DiscoveredSessionRecord {
        agent: agent.to_string(),
        machine_id: machine_id.to_string(),
        native_id: final_native_id,
        cwd: cwd.unwrap_or_default(),
        title: final_title,
        model,
        updated_at: final_updated,
        source_path: path.display().to_string(),
        size,
        mtime,
        parse_offset: size,
        tokens_used,
        resume_command: None,
        resume_command_known: false,
    })
}

fn inspect_json_value(
    value: &Value,
    native_id: &mut Option<String>,
    cwd: &mut Option<String>,
    title: &mut Option<String>,
    model: &mut Option<String>,
    updated_at: &mut Option<String>,
    tokens_used: &mut u64,
) {
    let Some(obj) = value.as_object() else {
        return;
    };

    if native_id.is_none() {
        for key in ["session_id", "sessionId", "thread_id", "threadId", "id"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                *native_id = Some(s.trim().to_string());
                break;
            }
        }
    }

    if cwd.is_none() {
        for key in [
            "cwd",
            "workspace_path",
            "workspacePath",
            "project_path",
            "projectPath",
        ] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                *cwd = Some(s.trim().to_string());
                break;
            }
        }
    }

    if model.is_none() {
        for key in ["model", "model_name", "modelName"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                *model = Some(s.trim().to_string());
                break;
            }
        }
    }

    if title.is_none() {
        for key in ["title", "summary", "prompt"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                *title = Some(s.trim().to_string());
                break;
            }
        }
        if title.is_none() {
            let from_user = obj.get("role").and_then(Value::as_str) == Some("user");
            // Cursor agent-transcripts nest text under `message.content`; accept that shape too.
            if (from_user || obj.contains_key("content"))
                && let Some(text) = extract_message_text(obj)
            {
                *title = Some(text);
            }
        }
    }

    if updated_at.is_none() {
        for key in [
            "updated_at",
            "updatedAt",
            "timestamp",
            "created_at",
            "createdAt",
        ] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                *updated_at = Some(s.trim().to_string());
                break;
            }
        }
    }
    if updated_at.is_none() {
        for key in [
            "updatedAtMs",
            "createdAtMs",
            "updated_at_ms",
            "created_at_ms",
        ] {
            if let Some(ms) = obj
                .get(key)
                .and_then(|v| v.as_i64().or_else(|| v.as_u64().map(|u| u as i64)))
            {
                // Cursor meta uses epoch milliseconds.
                let secs = if ms > 10_000_000_000 { ms / 1000 } else { ms };
                *updated_at = Some(unix_secs_to_rfc3339(secs));
                break;
            }
        }
    }

    // Check payload / usage / info nested objects without touching any secret string fields.
    if let Some(total) = obj
        .get("total_tokens")
        .or_else(|| obj.get("totalTokens"))
        .or_else(|| obj.get("used_tokens"))
        .or_else(|| obj.get("usedTokens"))
        .and_then(Value::as_u64)
    {
        *tokens_used = (*tokens_used).max(total);
    } else if let (Some(inp), Some(out)) = (
        obj.get("input_tokens")
            .or_else(|| obj.get("inputTokens"))
            .and_then(Value::as_u64),
        obj.get("output_tokens")
            .or_else(|| obj.get("outputTokens"))
            .and_then(Value::as_u64),
    ) {
        *tokens_used = (*tokens_used).max(inp.saturating_add(out));
    }

    for nested_key in ["payload", "usage", "info", "session", "message"] {
        if let Some(nested) = obj.get(nested_key) {
            inspect_json_value(
                nested,
                native_id,
                cwd,
                title,
                model,
                updated_at,
                tokens_used,
            );
        }
    }
}

fn extract_message_text(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(s) = obj.get("text").and_then(Value::as_str) {
        return (!s.trim().is_empty()).then(|| s.trim().to_string());
    }
    if let Some(s) = obj.get("content").and_then(Value::as_str) {
        return (!s.trim().is_empty()).then(|| s.trim().to_string());
    }
    if let Some(arr) = obj.get("content").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.get("text").and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return Some(s.trim().to_string());
            }
        }
    }
    None
}

fn normalize_agent(raw: &str) -> &str {
    match raw.to_ascii_lowercase().as_str() {
        "cursor" | "cursor-acp" | "cursor-cli" => "cursor-acp",
        "claude" | "claude-code" => "claude",
        "codex" => "codex",
        "dsh" => "dsh",
        "agy" | "antigravity" => "agy",
        "gemini" | "gemini-cli" => "gemini-cli",
        "opencode" => "opencode",
        _ => raw,
    }
}

/// Cursor on-disk layout: keep chat/ACP `meta.json` and IDE transcript jsonl; skip subagents.
fn keep_cursor_discovery_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if normalized.contains("/agent-transcripts/") {
        return !normalized.contains("/subagents/")
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    }
    if file_name.eq_ignore_ascii_case("meta.json") {
        return normalized.contains("/.cursor/chats/")
            || normalized.contains("/.cursor/acp-sessions/")
            || normalized.contains("/.cursor/sessions/");
    }
    normalized.contains("/.cursor/sessions/")
}

fn looks_like_uuid(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.len() < 32 || trimmed.len() > 64 {
        return false;
    }
    let mut hex = 0usize;
    let mut hyphen = 0usize;
    for ch in trimmed.chars() {
        match ch {
            '0'..='9' | 'a'..='f' | 'A'..='F' => hex += 1,
            '-' => hyphen += 1,
            _ => return false,
        }
    }
    hex >= 32 && hyphen <= 4
}

fn uuid_stem(stem: &str) -> Option<String> {
    looks_like_uuid(stem).then(|| stem.trim().to_string())
}

fn parent_dir_uuid(path: &Path) -> Option<String> {
    path.parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .and_then(uuid_stem)
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let single_line = input.lines().next().unwrap_or(input).trim();
    if single_line.chars().count() <= max_chars {
        return single_line.to_string();
    }
    let truncated: String = single_line
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    format!("{truncated}…")
}

fn modified_unix_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn unix_secs_to_rfc3339(secs: i64) -> String {
    OffsetDateTime::from_unix_timestamp(secs)
        .ok()
        .and_then(|dt| dt.format(&Rfc3339).ok())
        .unwrap_or_else(rfc3339_now)
}

fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

pub fn parse_ioreg_gpu_utilization(output: &str) -> Option<f64> {
    for key in ["Device Utilization %", "Renderer Utilization %"] {
        for line in output.lines() {
            if let Some(pos) = line.find(key) {
                let tail = &line[pos + key.len()..];
                if let Some(sep_idx) = tail.find(['=', ':']) {
                    let after_sep = tail[sep_idx + 1..].trim_start();
                    let value = after_sep
                        .trim_start_matches('"')
                        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '}' | '"'))
                        .next()
                        .unwrap_or("");
                    if let Ok(val) = value.parse::<f64>()
                        && val.is_finite()
                        && (0.0..=100.0).contains(&val)
                    {
                        return Some((val * 10.0).round() / 10.0);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_macos_vm_stat(vm_stat_out: &str, total_bytes: u64) -> Option<(u64, u64, f64)> {
    if total_bytes == 0 {
        return None;
    }
    let mut page_size: Option<u64> = None;
    let mut active_pages: Option<u64> = None;
    let mut wired_pages: Option<u64> = None;
    let mut compressor_pages: Option<u64> = None;

    for line in vm_stat_out.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("page size of ") {
            let after = &trimmed[idx + "page size of ".len()..];
            if let Some(num) = after.split_whitespace().next()
                && let Ok(parsed) = num.parse::<u64>()
                && parsed > 0
            {
                page_size = Some(parsed);
            }
        }
        let parse_pages = |prefix: &str| -> Option<u64> {
            trimmed.strip_prefix(prefix).and_then(|rest| {
                rest.trim()
                    .trim_end_matches('.')
                    .replace(',', "")
                    .parse::<u64>()
                    .ok()
            })
        };
        if let Some(val) = parse_pages("Pages active:") {
            active_pages = Some(val);
        } else if let Some(val) = parse_pages("Pages wired down:") {
            wired_pages = Some(val);
        } else if let Some(val) = parse_pages("Pages occupied by compressor:") {
            compressor_pages = Some(val);
        }
    }

    let used_pages = active_pages?
        .checked_add(wired_pages?)?
        .checked_add(compressor_pages?)?;
    let used_bytes = used_pages.checked_mul(page_size?)?;
    if used_bytes > total_bytes {
        return None;
    }
    let pct =
        (((used_bytes as f64 / total_bytes as f64) * 1000.0).round() / 10.0).clamp(0.0, 100.0);
    Some((used_bytes, total_bytes, pct))
}

pub fn parse_df_k_root(output: &str) -> Option<(u64, u64, f64)> {
    let data_line = output
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !line.starts_with("Filesystem"))?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let cap_idx = cols
        .iter()
        .position(|c| c.ends_with('%'))
        .filter(|&i| i >= 3);
    let (total_kb, avail_kb) = if let Some(i) = cap_idx {
        (
            cols[i - 3].parse::<u64>().ok()?,
            cols[i - 1].parse::<u64>().ok()?,
        )
    } else {
        (cols[1].parse::<u64>().ok()?, cols[3].parse::<u64>().ok()?)
    };
    if total_kb == 0 || avail_kb > total_kb {
        return None;
    }
    let total_bytes = total_kb.checked_mul(1024)?;
    let avail_bytes = avail_kb.checked_mul(1024)?;
    let used_bytes = total_bytes - avail_bytes;
    let pct =
        (((used_bytes as f64 / total_bytes as f64) * 1000.0).round() / 10.0).clamp(0.0, 100.0);
    Some((used_bytes, total_bytes, pct))
}

fn run_cmd_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

pub(crate) fn sample_observation(
    source: &str,
    sampled_at: Option<&str>,
    any: bool,
    partial: bool,
) -> MachineObservation {
    let age = sampled_at
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .map(|sample| (OffsetDateTime::now_utc() - sample).whole_seconds());
    let (status, reason) = match age {
        None => ("unavailable", Some("sample_time_missing_or_invalid")),
        Some(age) if age < -5 => ("unavailable", Some("sample_time_in_future")),
        _ if !any => ("unavailable", Some("metrics_unavailable")),
        Some(age) if age > 60 => ("stale", Some("sample_older_than_60_seconds")),
        _ if partial => (
            "partial",
            Some("one_or_more_metrics_or_quota_sources_unavailable"),
        ),
        _ => ("available", None),
    };
    MachineObservation {
        status: status.into(),
        source: source.into(),
        sampled_at: sampled_at.map(str::to_owned),
        reason: reason.map(str::to_owned),
    }
}

pub(crate) fn annotate_system_metrics(metrics: &mut MachineSystemMetrics, source: &str) {
    for percent in [
        &mut metrics.cpu_percent,
        &mut metrics.gpu_percent,
        &mut metrics.memory_percent,
        &mut metrics.disk_percent,
    ] {
        if percent.is_some_and(|value| !value.is_finite() || !(0.0..=100.0).contains(&value)) {
            *percent = None;
        }
    }
    if metrics
        .cpu_sample_window_ms
        .is_some_and(|ms| !(1..=60_000).contains(&ms))
    {
        metrics.cpu_percent = None;
    }
    if metrics.cpu_percent.is_none() {
        metrics.cpu_sample_window_ms = None;
    }
    if metrics.memory_total_bytes == Some(0)
        || matches!((metrics.memory_used_bytes,metrics.memory_total_bytes),(Some(used),Some(total)) if used>total)
    {
        metrics.memory_used_bytes = None;
        metrics.memory_total_bytes = None;
        metrics.memory_percent = None;
    }
    if metrics.disk_total_bytes == Some(0)
        || matches!((metrics.disk_used_bytes,metrics.disk_total_bytes),(Some(used),Some(total)) if used>total)
    {
        metrics.disk_used_bytes = None;
        metrics.disk_total_bytes = None;
        metrics.disk_percent = None;
    }
    let available = [
        metrics.cpu_percent.is_some(),
        metrics.gpu_percent.is_some(),
        metrics.memory_used_bytes.is_some(),
        metrics.disk_used_bytes.is_some(),
    ];
    let observation = sample_observation(
        source,
        metrics.sampled_at.as_deref(),
        available.iter().any(|v| *v),
        !available.iter().all(|v| *v),
    );
    if observation.status == "unavailable"
        && observation.reason.as_deref() != Some("metrics_unavailable")
    {
        let sampled_at = metrics.sampled_at.clone();
        *metrics = MachineSystemMetrics {
            sampled_at,
            ..Default::default()
        };
    }
    metrics.observation = Some(observation);
}

/// On-demand hardware utilization collector for the local host (no timers).
pub fn sample_local_system_metrics(custom_root: Option<&Path>) -> MachineSystemMetrics {
    if let Some(root) = custom_root {
        let usage_file = root.join(".pharos/usage.json");
        let parsed = match fs::read_to_string(&usage_file) {
            Ok(raw) => match serde_json::from_str::<LocalUsageOverrideFile>(&raw) {
                Ok(parsed) => Some(parsed),
                Err(_) => return unavailable_telemetry("telemetry_file_invalid"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return unavailable_telemetry("telemetry_file_unreadable"),
        };
        if let Some(mut metrics) = parsed.and_then(|data| data.system_metrics) {
            annotate_system_metrics(&mut metrics, "local_telemetry_file");
            return metrics;
        }
    }

    let cpu = crate::machine_cpu::sample();

    let gpu_percent = if cfg!(target_os = "macos") {
        run_cmd_stdout(
            "ioreg",
            &["-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"],
        )
        .and_then(|out| parse_ioreg_gpu_utilization(&out))
    } else {
        None
    };

    let (memory_used_bytes, memory_total_bytes, memory_percent) = if cfg!(target_os = "macos") {
        let total = run_cmd_stdout("sysctl", &["-n", "hw.memsize"])
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        match run_cmd_stdout("vm_stat", &[]).and_then(|out| parse_macos_vm_stat(&out, total)) {
            Some((used, total_b, pct)) => (Some(used), Some(total_b), Some(pct)),
            None => (None, (total > 0).then_some(total), None),
        }
    } else {
        (None, None, None)
    };

    let (disk_used_bytes, disk_total_bytes, disk_percent) =
        match run_cmd_stdout("df", &["-k", "/"]).and_then(|out| parse_df_k_root(&out)) {
            Some((used, total_b, pct)) => (Some(used), Some(total_b), Some(pct)),
            None => (None, None, None),
        };

    let mut metrics = MachineSystemMetrics {
        observation: None,
        cpu_percent: cpu.as_ref().map(|sample| sample.percent),
        cpu_sample_window_ms: cpu.as_ref().map(|sample| sample.window_ms),
        gpu_percent,
        memory_used_bytes,
        memory_total_bytes,
        memory_percent,
        disk_used_bytes,
        disk_total_bytes,
        disk_percent,
        sampled_at: Some(rfc3339_now()),
    };
    annotate_system_metrics(
        &mut metrics,
        if cfg!(target_os = "macos") {
            "local_macos_cpu_ticks_and_os_commands"
        } else {
            "local_os_commands"
        },
    );
    metrics
}

fn unavailable_telemetry(reason: &str) -> MachineSystemMetrics {
    MachineSystemMetrics {
        observation: Some(MachineObservation {
            status: "unavailable".into(),
            source: "local_telemetry_file".into(),
            sampled_at: None,
            reason: Some(reason.into()),
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_vendor_files_for_one_native_session_do_not_duplicate_inventory_or_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".codex/sessions");
        fs::create_dir_all(&folder).unwrap();
        for (file, total) in [("first.jsonl", 10), ("second.jsonl", 20)] {
            fs::write(
                folder.join(file),
                serde_json::json!({"session_id":"same-native","total_tokens":total}).to_string(),
            )
            .unwrap();
        }
        let lifecycle = LifecycleStore::open_in_memory().unwrap();
        let scan = scan_local_sessions("local", Some(dir.path()), &lifecycle);
        assert_eq!(
            scan.records.len(),
            1,
            "one native Session must produce one logical record"
        );
        assert_eq!(
            scan.records[0].tokens_used, 20,
            "duplicate files must not be summed"
        );
        let merged = merge_machine_sessions("local", vec![], scan);
        assert_eq!(merged.sessions.len(), 1);
        assert_eq!(
            lifecycle
                .list_discovered_sessions(Some("local"))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn metrics_reject_future_samples_and_inconsistent_capacity() {
        let mut future = MachineSystemMetrics {
            cpu_percent: Some(10.0),
            sampled_at: Some("2999-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        annotate_system_metrics(&mut future, "fixture");
        assert!(future.cpu_percent.is_none());
        assert_eq!(
            future.observation.unwrap().reason.as_deref(),
            Some("sample_time_in_future")
        );
        let mut invalid = MachineSystemMetrics {
            memory_used_bytes: Some(20),
            memory_total_bytes: Some(10),
            memory_percent: Some(200.0),
            sampled_at: Some(rfc3339_now()),
            ..Default::default()
        };
        annotate_system_metrics(&mut invalid, "fixture");
        assert!(invalid.memory_used_bytes.is_none());
        assert!(invalid.memory_percent.is_none());
        assert_eq!(invalid.observation.unwrap().status, "unavailable");
    }

    #[test]
    fn discovered_tokens_do_not_fabricate_account_quota() {
        let descriptor = crate::hosts::HostRegistry::with_local_host()
            .get_host("local")
            .unwrap();
        let agent = AgentPresence {
            provider: "codex".into(),
            installed: true,
            version: None,
            logged_in: true,
            auth_method: None,
            capabilities: Vec::new(),
            probe: "test".into(),
            detail: None,
        };
        let sessions = MachineSessionsResponse {
            total_sessions: None,
            observation: None,
            machine_id: "local".into(),
            inventory_stale: false,
            stale_providers: Vec::new(),
            sessions: Vec::new(),
        };
        let tokens = HashMap::from([("codex".to_string(), 200_000)]);
        let usage =
            build_machine_usage(&descriptor, &[agent], &sessions, &tokens, None, None, None);
        let codex = usage
            .providers
            .iter()
            .find(|provider| provider.id == "codex")
            .unwrap();
        assert_eq!(codex.tokens_used, Some(200_000));
        assert!(codex.windows.is_empty());
    }

    #[test]
    fn invalid_cpu_sample_window_is_not_a_valid_cpu_observation() {
        let mut metrics: MachineSystemMetrics = serde_json::from_value(serde_json::json!({
            "cpuPercent":42.0,
            "cpuSampleWindowMs":0,
            "sampledAt":rfc3339_now()
        }))
        .unwrap();
        annotate_system_metrics(&mut metrics, "local_telemetry_file");
        assert!(
            metrics.cpu_percent.is_none(),
            "zero-duration CPU samples cannot describe utilization"
        );
    }

    #[test]
    fn parse_ioreg_gpu_utilization_extracts_device_or_renderer_percent() {
        let sample = r#"
          | "PerformanceStatistics" = {"Alloc system memory"=1234,"Device Utilization %"=23,"Renderer Utilization %"=18}
        "#;
        assert_eq!(parse_ioreg_gpu_utilization(sample), Some(23.0));
        let fallback = r#"
          | "PerformanceStatistics" = {"Renderer Utilization %": 42}
        "#;
        assert_eq!(parse_ioreg_gpu_utilization(fallback), Some(42.0));
        assert_eq!(parse_ioreg_gpu_utilization("no gpu metrics here"), None);
    }

    #[test]
    fn incomplete_or_inconsistent_native_hardware_values_are_unknown() {
        let header = "Mach Virtual Memory Statistics: (page size of 4096 bytes)\n";
        let counters =
            "Pages active: 10.\nPages wired down: 20.\nPages occupied by compressor: 5.\n";
        assert!(
            parse_macos_vm_stat(counters, 1_000_000).is_none(),
            "page size is required, not assumed"
        );
        assert!(
            parse_macos_vm_stat(&(header.to_owned() + "Pages active: 10.\n"), 1_000_000).is_none(),
            "missing counters are unknown, not zero"
        );
        assert!(
            parse_macos_vm_stat(&(header.to_owned() + counters), 4096).is_none(),
            "inconsistent bytes must not be clamped to total"
        );
        assert!(parse_ioreg_gpu_utilization("\"Device Utilization %\"=140").is_none());
        assert!(parse_ioreg_gpu_utilization("\"Device Utilization %\"=-5").is_none());
        assert!(parse_df_k_root("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/test 100 20 150 10% /\n").is_none());
    }

    #[test]
    fn parse_macos_vm_stat_computes_used_bytes_and_percent() {
        let vm_stat = "\
Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                              1000.
Pages active:                            100000.
Pages wired down:                        50000.
Pages occupied by compressor:            10000.
";
        let total_bytes = 16_u64 * 1024 * 1024 * 1024;
        let expected_used = (100_000 + 50_000 + 10_000) * 16_384_u64;
        let (used, total, pct) = parse_macos_vm_stat(vm_stat, total_bytes).expect("parsed");
        assert_eq!(used, expected_used);
        assert_eq!(total, total_bytes);
        assert_eq!(pct, 15.3);
        assert_eq!(parse_macos_vm_stat(vm_stat, 0), None);
    }

    #[test]
    fn parse_df_k_root_extracts_total_used_and_percent() {
        let df_out = "\
Filesystem     1024-blocks      Used Available Capacity iused     ifree %iused  Mounted on
/dev/disk3s1s1   500000000  50000000 300000000    15%  400000 3000000000    0%   /
";
        let (used, total, pct) = parse_df_k_root(df_out).expect("parsed");
        assert_eq!(total, 500_000_000 * 1024);
        assert_eq!(used, 200_000_000 * 1024);
        assert_eq!(pct, 40.0);
        assert_eq!(parse_df_k_root("Filesystem\n"), None);
    }

    #[test]
    fn gemini_identity_never_uses_an_antigravity_resume_command() {
        for provider in ["gemini", "gemini-cli"] {
            assert_eq!(normalize_agent(provider), "gemini-cli");
            assert_eq!(resume_command_for(provider, "native-id"), None);
            assert_ne!(normalize_agent(provider), normalize_agent("agy"));
        }
        assert_eq!(resume_command_for("antigravity", "native-id").as_deref(), Some("agy --conversation native-id"));
    }

    #[test]
    fn scan_local_sessions_discovers_agy_sqlite_conversation_summaries() {
        let dir = tempfile::TempDir::new().unwrap();
        let cli_dir = dir.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&cli_dir).unwrap();
        let db_path = cli_dir.join("conversation_summaries.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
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
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0)",
            rusqlite::params![
                "08f47c82-9cb4-4cb6-b60f-bb5cbac0c4a7",
                "De-mock Antigravity CLI",
                "Preview text",
                12,
                "2026-11-15 09:15:11.579143+00:00",
                "[\"file:///Users/test/pharos\"]",
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, nesting_depth, killed)
             VALUES ('killed-conv', 'Killed', '', 1, '2026-11-15 08:00:00+00:00', '[]', 0, 1)",
            [],
        )
        .unwrap();
        drop(conn);

        let store = LifecycleStore::open_in_memory().unwrap();
        let scan = scan_local_sessions("local", Some(dir.path()), &store);
        assert_eq!(scan.records.len(), 1, "records: {:?}", scan.records);
        let rec = &scan.records[0];
        assert_eq!(rec.agent, "agy");
        assert_eq!(rec.native_id, "08f47c82-9cb4-4cb6-b60f-bb5cbac0c4a7");
        assert_eq!(rec.title, "De-mock Antigravity CLI");
        assert_eq!(rec.cwd, "/Users/test/pharos");
        assert_eq!(
            resume_command_for(&rec.agent, &rec.native_id).as_deref(),
            Some("agy --conversation 08f47c82-9cb4-4cb6-b60f-bb5cbac0c4a7")
        );
    }

    #[test]
    fn cursor_meta_and_transcripts_use_parent_uuid_when_body_lacks_id() {
        let dir = tempfile::tempdir().unwrap();
        let chat = dir
            .path()
            .join(".cursor/chats/workspacehash/0816c897-9816-49b9-94b7-f4e32c7a9e5f");
        std::fs::create_dir_all(&chat).unwrap();
        std::fs::write(
            chat.join("meta.json"),
            r#"{"schemaVersion":1,"createdAtMs":1700000000000,"updatedAtMs":1700000060000,"hasConversation":true}"#,
        )
        .unwrap();
        let acp = dir
            .path()
            .join(".cursor/acp-sessions/2c24e8c2-09b1-4a82-961e-07b6240f8df6");
        std::fs::create_dir_all(&acp).unwrap();
        std::fs::write(
            acp.join("meta.json"),
            r#"{"schemaVersion":1,"cwd":"/work/pharos","title":"ACP live"}"#,
        )
        .unwrap();
        let transcript = dir.path().join(
            ".cursor/projects/Users-test-pharos/agent-transcripts/9db16a28-f9bd-4bd6-bb80-032f453bedab",
        );
        std::fs::create_dir_all(&transcript).unwrap();
        std::fs::write(
            transcript.join("9db16a28-f9bd-4bd6-bb80-032f453bedab.jsonl"),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"Fix Cursor discovery"}]}}
"#,
        )
        .unwrap();
        // Subagent transcript must be ignored.
        let sub = transcript.join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("deadbeef-0000-4000-8000-000000000001.jsonl"),
            r#"{"role":"user","message":{"content":[{"type":"text","text":"subagent"}]}}
"#,
        )
        .unwrap();

        let store = LifecycleStore::open_in_memory().unwrap();
        let scan = scan_local_sessions("local", Some(dir.path()), &store);
        let cursor: Vec<_> = scan
            .records
            .iter()
            .filter(|r| r.agent == "cursor-acp")
            .collect();
        assert_eq!(
            cursor.len(),
            3,
            "expected chat+acp+transcript, got {:?}",
            cursor
                .iter()
                .map(|r| (&r.native_id, &r.title, &r.cwd))
                .collect::<Vec<_>>()
        );
        let chat_rec = cursor
            .iter()
            .find(|r| r.native_id == "0816c897-9816-49b9-94b7-f4e32c7a9e5f")
            .unwrap();
        assert!(
            chat_rec.updated_at.starts_with("2023-11-14")
                || chat_rec.updated_at.starts_with("2023-11-15")
        );
        let acp_rec = cursor
            .iter()
            .find(|r| r.native_id == "2c24e8c2-09b1-4a82-961e-07b6240f8df6")
            .unwrap();
        assert_eq!(acp_rec.title, "ACP live");
        assert_eq!(acp_rec.cwd, "/work/pharos");
        let transcript_rec = cursor
            .iter()
            .find(|r| r.native_id == "9db16a28-f9bd-4bd6-bb80-032f453bedab")
            .unwrap();
        assert!(transcript_rec.title.contains("Fix Cursor discovery"));
        assert!(!scan.stale_providers.iter().any(|p| p == "cursor-acp"));
    }
}
