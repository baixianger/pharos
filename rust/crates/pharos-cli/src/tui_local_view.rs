//! Local Session browser, independent of Server authentication.
#[path = "tui_session_create.rs"]
mod tui_session_create;
use crate::tui_local_node::{LocalInventory, LocalNode, SessionRow};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::Modifier,
    widgets::{List, ListItem, ListState, Paragraph, Wrap},
};
use std::{sync::mpsc, thread};
pub(crate) use tui_session_create::RemoteCreateAction;

#[derive(Clone, Debug, PartialEq, Eq)]
enum MachineRoute {
    Local,
    Lan(String),
    Server(String),
}
#[derive(Clone, Copy)]
enum LanKind {
    Inventory,
    Usage,
    History,
}
enum LanJob {
    Discover,
    Read {
        id: String,
        kind: LanKind,
        session: Option<String>,
        generation: u64,
    },
}
#[derive(Debug)]
enum LanReply {
    Peers(Result<Vec<String>, String>),
    Inventory(String, u64, Result<serde_json::Value, String>),
    Usage(String, u64, Result<serde_json::Value, String>),
    History(String, u64, Result<serde_json::Value, String>),
}
struct IdentityJob { epoch: u64, origin: String, tenant: String, host: String, nodes: Vec<String> }
struct IdentityReply { epoch: u64, matched: Option<String> }
enum Command {
    Inventory(u64),
    Usage(u64, bool),
    History(u64, String, Option<String>),
    Send(u64, String, String, String, String),
    DeliveryOptions(u64, String),
    Config(u64, String),
    Progress(u64, String),
    PatchConfig(u64, String, serde_json::Value),
    Receipt(u64, String),
    Pending(u64),
    Queued(u64, String, String),
    QueueCheck(u64,String,String,String),
    Forget(u64, [String; 4]),
}
enum Reply {
    Inventory(u64, Result<LocalInventory, String>),
    Usage(u64, Result<(serde_json::Value, serde_json::Value), String>),
    History(u64, Option<String>, Result<serde_json::Value, String>),
    Send(u64, Result<serde_json::Value, (bool, String)>),
    DeliveryOptions(u64, String, Result<serde_json::Value, String>),
    Config(u64, String, Result<serde_json::Value, String>),
    Progress(u64, String, Result<serde_json::Value, String>),
    Receipt(u64, Result<serde_json::Value, String>),
    Pending(u64, Result<Option<serde_json::Value>, String>),
    Queued(u64, Result<(Vec<serde_json::Value>,usize), String>),
    QueueCheck(u64, Result<serde_json::Value, String>),
    Forget(u64, Result<(), String>),
}
fn parse_lan_peers(v: serde_json::Value) -> Result<Vec<String>, String> {
    if v["source"] != "lan" {
        return Err("Invalid LAN discovery response".into());
    }
    let mut ids = Vec::new();
    for peer in v["peers"].as_array().ok_or("Invalid LAN peer list")? {
        let id = peer["nodeId"]
            .as_str()
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 256
                    && *v != "."
                    && *v != ".."
                    && !v.contains('/')
                    && !v.chars().any(char::is_control)
            })
            .ok_or("Invalid LAN peer")?;
        if !ids.iter().any(|v| v == id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}
fn safe(value: &str) -> String {
    value
        .chars()
        .filter(|c| (!c.is_control() || *c == '\n' || *c == '\t') && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}
fn single_line(value: &str) -> String {
    value.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect()
}
fn session_icon(provider: &str) -> &'static str {
    match provider.to_ascii_lowercase().as_str() {
        "codex" => "◇", "claude" => "✳", "agy" | "gemini" | "antigravity" | "gemini-cli" => "✦",
        "cursor" | "cursor-acp" => "▸", "dsh" => "≋", "acp" => "↔",
        "grokbot" => "✕", "opencode" => "□", _ => "·",
    }
}
fn truncate_line(value: &str, width: usize) -> String {
    let value = single_line(value);
    if ratatui::text::Span::raw(value.clone()).width() <= width { return value; }
    if width == 0 { return String::new(); }
    let mut out = String::new();
    let mut used = 0;
    for c in value.chars() {
        let n = ratatui::text::Span::raw(c.to_string()).width();
        if used + n > width - 1 { break; }
        out.push(c); used += n;
    }
    out.push('…'); out
}
fn draft_lines(text: &str, width: usize) -> (Vec<String>, usize) {
    crate::tui_input::draft_lines(text, width)
}
fn project_label(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(path)
}
fn provider_label(provider: &str) -> &'static str {
    match provider.to_ascii_lowercase().as_str() { "codex" => "Codex", "claude" | "claude code" | "claude-code" | "claudecode" => "Claude", "gemini" | "gemini-cli" => "Gemini", "agy" | "antigravity" => "Antigravity", "cursor" | "cursor-acp" => "Cursor", "dsh" | "deepseek" => "DSH", "acp" => "ACP", "grokbot" => "Grok", "opencode" => "OpenCode", _ => "Agent" }
}
fn session_label(row: &SessionRow, selected: bool, width: usize) -> String {
    let label = provider_label(&row.provider);
    let provider = if label == "Agent" { row.provider.as_str() } else { label };
    let prefix = format!("{} {} {} ", if selected { "›" } else { " " }, crate::tui_style::provider_code(&row.provider), provider);
    let prefix_width = ratatui::text::Span::raw(prefix.clone()).width();
    if prefix_width > width {
        let mut out = String::new();
        let mut used = 0;
        for c in prefix.chars() {
            let n = ratatui::text::Span::raw(c.to_string()).width();
            if used + n > width { break; }
            out.push(c); used += n;
        }
        return out;
    }
    let title = single_line(&row.title);
    let available = width.saturating_sub(prefix_width);
    let title_width = ratatui::text::Span::raw(title.clone()).width();
    if title_width <= available { return format!("{prefix}{title}"); }
    if available == 0 { return prefix; }
    let mut out = prefix;
    let mut used = 0;
    for c in title.chars() {
        let n = ratatui::text::Span::raw(c.to_string()).width();
        if used + n > available - 1 { break; }
        out.push(c); used += n;
    }
    out.push('…');
    out
}
fn session_logo_label(row: &SessionRow, selected: bool, width: usize, logo: bool) -> String {
    if !logo { return session_label(row, selected, width); }
    // Portable cell images are too small to identify a provider reliably in one row.
    // Keep the readable provider name until a verified native image can replace it.
    truncate_line(&format!("{}   {} {}", if selected { "›" } else { " " }, provider_label(&row.provider), single_line(&row.title)), width)
}
fn visible_rows<'a>(rows: &'a [SessionRow], query: &str, recent: bool) -> Vec<&'a SessionRow> {
    let mut rows: Vec<_> = rows.iter().collect();
    if recent {
        rows.sort_by(|a, b| {
            let timestamp = |s: &str| time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok().map(|v| v.unix_timestamp_nanos());
            timestamp(&b.updated_at).cmp(&timestamp(&a.updated_at))
        });

    }
    let query = query.to_lowercase();
    rows.into_iter().filter(|r| query.is_empty() || format!("{} {} {}", r.title, r.project, r.provider).to_lowercase().contains(&query)).collect()
}

#[derive(Clone)]
enum SessionItem<'a> { Project(String), Row(&'a SessionRow) }
fn grouped_rows<'a>(rows: Vec<&'a SessionRow>, collapsed: &std::collections::HashSet<String>) -> Vec<SessionItem<'a>> {
    let mut groups: Vec<(String, Vec<&SessionRow>)> = Vec::new();
    for row in rows {
        let name = if row.project.trim().is_empty() { "Other".to_string() } else { single_line(&row.project) };
        if let Some((_, entries)) = groups.iter_mut().find(|(project, _)| *project == name) { entries.push(row); }
        else { groups.push((name, vec![row])); }
    }
    let mut out = Vec::new();
    for (name, rows) in groups {
        out.push(SessionItem::Project(name.clone()));
        if !collapsed.contains(&name) { out.extend(rows.into_iter().map(SessionItem::Row)); }
    }
    out
}
fn session_groups<'a>(rows: &'a [SessionRow], query: &str, collapsed: &std::collections::HashSet<String>, machine: bool, pinned: Option<&'a SessionRow>) -> Vec<SessionItem<'a>> {
    session_groups_limited(rows, query, collapsed, machine, pinned, (4, 4))
}
fn session_groups_limited<'a>(rows: &'a [SessionRow], query: &str, collapsed: &std::collections::HashSet<String>, machine: bool, pinned: Option<&'a SessionRow>, limits: (usize, usize)) -> Vec<SessionItem<'a>> {
    let mut recent = visible_rows(rows, query, !machine);
    if !machine {
        let mut counts = std::collections::HashMap::<&str, usize>::new();
        recent.retain(|row| {
            if !counts.contains_key(row.project.as_str()) && counts.len() >= limits.0 { return false; }
            let count = counts.entry(row.project.as_str()).or_default();
            if *count >= limits.1 { return false; }
            *count += 1;
            true
        });
    }
    if !machine {
        if let Some(row) = pinned.filter(|row| !recent.iter().any(|r| r.id == row.id)) { recent.push(row); }
    }
    let mut rows = recent;
    if machine {
        rows.sort_by(|a, b| {
            let timestamp = |s: &str| time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok().map(|v| v.unix_timestamp_nanos());
            timestamp(&b.updated_at).cmp(&timestamp(&a.updated_at))
        });
    }
    grouped_rows(rows, collapsed)
}
fn list_hit(area: Rect, offset: usize, position: Position, count: usize) -> Option<usize> {
    let inner = crate::tui_style::panel("").inner(area);
    if !inner.contains(position) {
        return None;
    }
    let index = offset.checked_add(usize::from(position.y - inner.y))?;
    (index < count).then_some(index)
}
fn prepend_history(mut older: Vec<serde_json::Value>, current: &mut Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    older.retain(|v| !current.iter().any(|old| old["turnId"] == v["turnId"]));
    older.append(current);
    older
}
/// Ordinary history-read failures (transport, timeout, 5xx) are not evidence
/// that the Session or its transcript disappeared, so the reader keeps what is
/// already on screen. Authentication, authorization and deleted-Session
/// failures are the exception: that content may no longer be the caller's to
/// display, so it is cleared instead of cached behind an error line.
pub(crate) fn history_error_clears_content(error: &str) -> bool {
    matches!(
        error
            .strip_prefix("HTTP ")
            .and_then(|v| v.get(..3))
            .and_then(|v| v.parse::<u16>().ok()),
        Some(401 | 403 | 404)
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_limits_apply_per_project_and_preserve_full_machine_inventory() {
        let rows: Vec<_> = (0..6).flat_map(|project| (0..6).map(move |n| SessionRow {
            id: format!("{project}-{n}"), title: format!("Session {n}"), project: format!("/p{project}"), provider: "codex".into(),
            updated_at: format!("2026-01-{:02}T00:00:00Z", project * 4 + n + 1),
        })).collect();
        let collapsed = std::collections::HashSet::new();
        let recent = session_groups_limited(&rows, "", &collapsed, false, None, (4, 4));
        assert_eq!(recent.iter().filter(|v| matches!(v, SessionItem::Project(_))).count(), 4);
        assert_eq!(recent.iter().filter(|v| matches!(v, SessionItem::Row(_))).count(), 16);
        let smaller = session_groups_limited(&rows, "", &collapsed, false, None, (2, 1));
        assert_eq!(smaller.iter().filter(|v| matches!(v, SessionItem::Row(_))).count(), 2);
        assert_eq!(session_groups_limited(&rows, "", &collapsed, true, None, (1, 1)).iter().filter(|v| matches!(v, SessionItem::Row(_))).count(), 36);
        let first = recent.iter().find_map(|v| if let SessionItem::Row(row) = v { Some(row.id.as_str()) } else { None });
        assert_eq!(first, Some("5-5"));
    }

    #[test]
    fn recent_is_bounded_sorted_and_unknown_timestamps_are_stable() {
        let rows: Vec<_> = (0..25).map(|i| SessionRow { id:i.to_string(), title:i.to_string(), project:String::new(), provider:"codex".into(), updated_at: if i < 2 { String::new() } else { format!("2026-01-{:02}T00:00:00Z", i) } }).collect();
        let recent = visible_rows(&rows, "", true);
        assert_eq!(recent.len(), 25);
        assert_eq!(recent[0].id, "24");
        assert_eq!(visible_rows(&rows, "", false).len(), 25);
        let unknown = visible_rows(&rows[..2], "", true);
        assert_eq!(unknown.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["0", "1"]);
    }
    #[test]
    fn session_row_is_single_line_and_truncated_to_terminal_width() {
        let row = SessionRow { id:"x".into(), title:"中文标题 and an exceptionally long English title".into(), project:String::new(), provider:"codex".into(), updated_at:String::new() };
        for width in [14usize, 26] {
            let label = session_label(&row, true, width);
            assert!(ratatui::text::Span::raw(label.clone()).width() <= width);
            assert!(label.starts_with("› CX Codex ") && label.ends_with('…'));
            let backend = ratatui::backend::TestBackend::new(width as u16, 2);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| f.render_widget(List::new(vec![ListItem::new(label.clone())]), f.area())).unwrap();
            let shown: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
            assert!(shown.contains("CX Codex") && shown.contains('…'));
        }
        for provider in ["codex", "claude", "agy", "cursor", "cursor-acp", "dsh", "acp", "grokbot", "opencode"] {
            assert_ne!(session_icon(provider), "·", "known Agent must have a glyph");
        }
        assert_eq!(session_icon("unrecognized"), "·");
    }
    #[test]
    fn create_cannot_replace_a_draft_or_pending_delivery() {
        let (mut view, commands, _, _) = test_view();
        let generation = view.generation;
        view.draft = "未发送".into();
        view.open_create();
        assert!(!view.create.visible);
        assert_eq!(view.draft, "未发送");
        view.draft.clear();
        view.pending_send = true;
        view.open_create();
        assert!(!view.create.visible);
        assert!(view.pending_send);
        assert_eq!(view.generation, generation);
        assert!(commands.try_recv().is_err());
    }
    #[test]
    fn machine_navigation_keeps_inflight_history_and_receipt_generation() {
        let (mut view, _, replies, _) = test_view();
        let generation = view.generation;
        view.history_loading = true;
        view.pending_send = true;
        view.select_machine();
        view.select_sessions();
        assert_eq!(view.generation, generation);
        replies.send(Reply::History(generation, None, Err("test history error".into()))).unwrap();
        replies.send(Reply::Receipt(generation, Ok(serde_json::json!({"receipt":{"state":"terminal","turn":{"status":"completed"}},"pending":{"sessionId":"other"}})))).unwrap();
        view.update();
        assert!(!view.history_loading);
        assert!(!view.pending_send);
    }
    #[test]
    fn identity_filter_uses_verified_id_and_preserves_draft_and_scope() {
        let (mut view, _, _, _) = test_view();
        view.all_nodes = vec![("local-server".into(), "Same name".into()), ("foreign".into(), "Same name".into())];
        view.local_identity_available = true;
        view.identity_match = Some("local-server".into());
        view.apply_identity_filter();
        assert_eq!(view.nodes, vec![("foreign".into(), "Same name".into())]);
        view.set_route(MachineRoute::Server("local-server".into()));
        view.draft = "unsent".into();
        view.apply_identity_filter();
        assert_eq!(view.nodes.len(), 2);
        assert!(matches!(view.route, MachineRoute::Server(_)));
        view.draft.clear();
        view.apply_identity_filter();
        assert!(matches!(view.route, MachineRoute::Local));
        assert_eq!(view.nodes.len(), 1);
        view.local_identity_available = false;
        view.apply_identity_filter();
        assert_eq!(view.nodes.len(), 2);
        view.set_nodes_scoped(view.all_nodes.clone(), "https://other.example".into(), Some("other-tenant".into()));
        assert!(view.identity_match.is_none());
        assert_eq!(view.nodes.len(), 2);
    }

    #[test]
    fn stale_identity_reply_does_not_filter_new_scope() {
        let (mut view, _, _, _) = test_view();
        let (tx, rx) = mpsc::channel();
        view.identity_rx = rx;
        view.all_nodes = vec![("id".into(), "Name".into())];
        view.local_identity_available = true;
        view.identity_epoch = 2;
        view.identity_inflight = Some(1);
        tx.send(IdentityReply { epoch: 1, matched: Some("id".into()) }).unwrap();
        view.update();
        assert!(view.identity_match.is_none());
        assert_eq!(view.nodes.len(), 1);
    }

    #[test]
    fn machine_groups_sort_recent_across_providers() {
        let rows = vec![
            SessionRow { id: "old".into(), title: "Old".into(), project: "/p".into(), provider: "claude".into(), updated_at: "2026-01-01T00:00:00Z".into() },
            SessionRow { id: "new".into(), title: "New".into(), project: "/p".into(), provider: "codex".into(), updated_at: "2026-02-01T00:00:00Z".into() },
        ];
        let groups = session_groups(&rows, "", &std::collections::HashSet::new(), true, None);
        let ids: Vec<_> = groups.iter().filter_map(|v| if let SessionItem::Row(r) = v { Some(r.id.as_str()) } else { None }).collect();
        assert_eq!(ids, ["new", "old"]);
    }

    #[test]
    fn opening_old_machine_session_does_not_select_an_unrelated_recent_row() {
        let (mut view, _, _, _) = test_view();
        let rows = (0..21).map(|i| SessionRow { id: format!("id{i}"), title: format!("Session {i}"), project: "/p".into(), provider: "codex".into(), updated_at: format!("2026-01-{:02}T00:00:00Z", i + 1) }).collect();
        view.inventory = Some(LocalInventory { machine_id: "m".into(), machine_name: "Local".into(), stale: false, rows });
        view.open_machine_sessions();
        let groups = session_groups(&view.inventory.as_ref().unwrap().rows, "", &view.collapsed_projects, true, None);
        view.selected = groups.iter().position(|v| matches!(v, SessionItem::Row(row) if row.id == "id0")).unwrap();
        view.open_selected();
        assert_eq!(view.opened_session.as_deref(), Some("id0"));
        assert_ne!(view.selected, usize::MAX);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        term.draw(|f| view.draw(f, f.area())).unwrap();
        assert_eq!(view.list.selected(), Some(view.selected));
        assert!(view.list.offset() <= view.selected && view.selected < view.list.offset() + usize::from(view.rects[2].height.saturating_sub(2)));
        view.inventory.as_mut().unwrap().rows.retain(|row| row.id != "id0");
        view.sync_opened_selection();
        let rows = session_groups(&view.inventory.as_ref().unwrap().rows, "", &view.collapsed_projects, false, view.pinned_session.as_ref());
        assert!(matches!(&rows[view.selected], SessionItem::Row(row) if row.id == "id0"));
    }

    #[test]
    fn dormant_send_requires_explicit_consent_and_preserves_draft() {
        let (mut view, commands, _, _) = test_view();
        view.machine=false; view.route=MachineRoute::Local; view.local_machine_id=Some("m".into());
        view.opened_session=Some("s".into()); view.send_allowed=true; view.delivery_mode="dormant".into(); view.composer_focus=true; view.draft="hello".into();
        let enter=Event::Key(crossterm::event::KeyEvent::new(KeyCode::Enter,KeyModifiers::NONE));
        view.handle(&enter); assert!(view.dormant_consent); assert!(commands.try_recv().is_err());
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Esc,KeyModifiers::NONE)));
        assert_eq!(view.draft,"hello"); assert!(commands.try_recv().is_err());
        view.handle(&enter); view.handle(&enter);
        assert!(matches!(commands.try_recv(),Ok(Command::Send(_,_,_,_,ref mode)) if mode == "dormant"));
    }
    #[test]
    fn slash_tab_completes_and_plain_tab_unfocuses() {
        let (mut view, commands, _, _) = test_view();
        view.machine=false; view.route=MachineRoute::Local; view.send_allowed=true; view.composer_focus=true;
        view.options.config=serde_json::json!({"nativeCommands":[{"name":"clear"}]});
        view.draft="/cle".into();
        let tab=Event::Key(crossterm::event::KeyEvent::new(KeyCode::Tab,KeyModifiers::NONE));
        view.handle(&tab); assert_eq!(view.draft,"/clear "); assert!(view.composer_focus);
        view.draft="normal".into(); view.handle(&tab); assert!(!view.composer_focus); assert_eq!(view.draft,"normal");
        assert!(commands.try_recv().is_err());
    }
    #[test]
    fn command_not_dispatched_unlocks_and_keeps_draft() {
        let (mut view, _, replies, _) = test_view();
        view.generation=3; view.pending_send=true; view.draft="/clear".into();
        replies.send(Reply::Receipt(3,Ok(serde_json::json!({"receipt":{"state":"not_dispatched"},"pending":{"transport":"nativeCommand","text":"/clear"}})))).unwrap();
        view.update(); assert!(!view.pending_send); assert_eq!(view.draft,"/clear");
    }
    #[test]
    fn unknown_slash_never_falls_back_to_message() {
        let (mut view, commands, _, _) = test_view();
        view.machine=false; view.route=MachineRoute::Local; view.local_machine_id=Some("m".into());
        view.opened_session=Some("s".into()); view.send_allowed=true; view.delivery_mode="live".into(); view.composer_focus=true; view.draft="/unknown".into();
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Enter,KeyModifiers::NONE)));
        assert!(!view.pending_send); assert_eq!(view.draft,"/unknown"); assert!(commands.try_recv().is_err());
    }
    #[test]
    fn image_slots_only_cover_visible_supported_rows_and_hide_for_modal() {
        let (mut view, _, _, _) = test_view();
        view.machine=false;
        view.inventory=Some(LocalInventory {machine_id:"m".into(),machine_name:"Local".into(),stale:false,rows:vec![
            SessionRow{id:"a".into(),title:"First".into(),project:"/p".into(),provider:"codex".into(),updated_at:String::new()},
            SessionRow{id:"b".into(),title:"Other".into(),project:"/p".into(),provider:"claude".into(),updated_at:String::new()}]});
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        term.draw(|f|view.draw(f,f.area())).unwrap(); assert!(view.visible_provider_slots().is_empty());
        view.set_image_providers(&["codex"]);term.draw(|f|view.draw(f,f.area())).unwrap();
        let slots=view.visible_provider_slots();assert_eq!(slots.len(),1);assert_eq!(slots[0].0,"codex");
        assert!(view.rects[2].contains(Position::new(slots[0].1.x,slots[0].1.y)));
        let visible:String=term.backend().buffer().content().iter().map(|c|c.symbol()).collect();
        assert!(visible.contains("Claude") && visible.contains("Codex"));
        view.options.open=true;assert!(view.visible_provider_slots().is_empty());
    }
    #[test]
    fn stream_retry_is_bounded_and_manual_refresh_is_read_only() {
        let (mut view, commands, _, _) = test_view();
        view.machine=false; view.opened_session=Some("test-session".into());
        for (index, seconds) in [1,2,4,4].into_iter().enumerate() {
            let before=std::time::Instant::now(); view.session_stream_failed();
            assert_eq!(view.stream_retry_failures,index as u8+1);
            assert!(view.stream_retry_at >= before + std::time::Duration::from_secs(seconds));
        }
        assert!(view.history_notice().unwrap().contains("paused"));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('r'),KeyModifiers::NONE)));
        assert_eq!(view.stream_retry_failures,0); assert!(view.stream_needs_resync);
        assert!(commands.try_recv().is_err());
        view.stream_retry_failures=4;
        view.stream_denied=Some((view.route.clone(),"test-session".into()));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('r'),KeyModifiers::NONE)));
        assert_eq!(view.stream_retry_failures,4);
    }
    #[test]
    fn modified_enter_inserts_newline_without_sending() {
        let (mut view, commands, _, _) = test_view();
        view.machine=false; view.composer_focus=true; view.send_allowed=true;
        for modifier in [KeyModifiers::ALT, KeyModifiers::SHIFT] {
            view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Enter,modifier)));
        }
        assert_eq!(view.draft,"\n\n"); assert!(commands.try_recv().is_err());
    }
    fn test_view() -> (LocalView, mpsc::Receiver<Command>, mpsc::Sender<Reply>, mpsc::Sender<LanReply>) {
        let (work, commands) = mpsc::channel();
        let (reply_tx, replies) = mpsc::channel();
        let (lan_tx, lan_rx) = mpsc::channel();
        let (identity_work, _) = mpsc::sync_channel(1);
        let (_, identity_rx) = mpsc::channel();
        let view = LocalView {
            refresh_work: work.clone(),
            work,
            replies,
            inventory: None,
            local_machine_id: None,
            local_machine_name: None,
            reopen_create: false,
            selected: 0,
            collapsed_projects: std::collections::HashSet::new(),
            query: String::new(),
            searching: false,
            body: String::new(),
            machine_usage: None,
            usage_sequence: 0, usage_inflight: None, usage_epoch: 0, usage_visible: false, usage_manual_pending: false, usage_next_refresh: std::time::Instant::now(),
            machine_body: (0..40).map(|i| format!("Line {i}\n")).collect(),
            generation: 0,
            scroll: 7,
            list: ListState::default(),
            rects: [Rect::default(); 3],
            history_rect: Rect::default(),
            opened_session: None, pinned_session: None, recent_limits: (4, 4),
            opened_title: String::new(),
            history_turns: Vec::new(),
            progress_todos: Vec::new(),
            progress_goal: None,
            queued_records: Vec::new(),
            queued_total: 0,
            queue_expanded: false,
            transcript_state: crate::tui_conversation::TranscriptState::default(),
            history_rendered: None, history_cache_dirty: true,
            history_prepare: crate::tui_history_prepare::HistoryPrepare::new(), history_prepared_key: None, history_requested_key: None, history_snapshot: std::sync::Arc::from([]), history_revision: 0, history_fold_revision: 0, history_anchor: None,
            history_cursor: None,
            history_loading: false,
            history_refreshing: false,
            history_refresh_failed: false,
            history_has_older_pages: false,
            history_next_refresh: std::time::Instant::now() + std::time::Duration::from_secs(5),
            history_bottom: 0,
            session_stream: None, stream_target: None, stream_denied: None, stream_dirty: false, stream_revision: 0, stream_auth: None, stream_tenant: None, stream_retry_at: std::time::Instant::now(), stream_retry_failures: 0, stream_retry_target: None, stream_needs_resync: false, stream_turns: Vec::new(), stream_completed: Default::default(),
            send_allowed: false,
            delivery_mode: "readOnly".into(),
            options: Default::default(), dormant_consent: false, diagnostic: String::new(), diagnostic_open: false, image_providers: Vec::new(), image_slots: Vec::new(),
            composer_focus: false,
            composer_rect: Rect::default(),
            draft_cursor: Default::default(),
            draft: String::new(),
            pending_send: false,
            pending_status: String::new(),
            forget_scope: None,
            pending_scope: None,
            drafts: Default::default(),
            forget_armed: false,
            refresh_rect: Rect::default(),
            machine_scroll: 0,
            machine: true,
            machine_sessions: false,
            view_switch_rect: Rect::default(),
            machine_stats_rect: Rect::default(),
            machine_details_rect: Rect::default(),
            group_toggle_rect: Rect::default(),
            machine_session_hits: Vec::new(),
            machine_follow_selection: false,
            machine_details: false,
            nodes: Vec::new(),
            nodes_loaded: false,
            all_nodes: Vec::new(), identity_scope: None, identity_epoch: 0, identity_match: None,
            identity_work, identity_rx, local_identity_available: false, identity_inflight: None, identity_needs_check: false, identity_checked_at: None,
            remote: None,
            route: MachineRoute::Local,
            lan_peers: Vec::new(),
            lan_status: "LAN not checked".into(),
            lan_busy: false,
            lan_work: mpsc::sync_channel(2).0,
            lan_rx,
            picker: false,
            picker_rect: Rect::default(),
            picker_offset: 0,
            node_rect: Rect::default(),
            machine_list_rect: Rect::default(),
            machine_list: ListState::default(),
            machine_cursor: 0,
            machine_focus: true,
            picker_selected: 0,
            remote_cursor: None,
            remote_loading: false,
            create: tui_session_create::SessionCreate::new(),
            create_rect: Rect::default(),
            created_session: None,
            load_more_rect: Rect::default(),
            action: None,
        };
        (view, commands, reply_tx, lan_tx)
    }
    #[test]
    fn remote_delivery_gates_the_composer() {
        let (mut view, _commands, _reply, _lan) = test_view();
        view.route = MachineRoute::Server("node".into());
        view.remote = Some("node".into());
        view.generation = 7;
        view.remote_delivery("node", 7, Ok(serde_json::json!({"mode":"readOnly","reason":"notOwned"})));
        assert!(!view.send_allowed);
        view.remote_delivery("node", 7, Ok(serde_json::json!({"mode":"nativeQueue","reason":"externalQueue"})));
        assert!(view.send_allowed);
        assert_eq!(view.delivery_mode, "nativeQueue");
        view.remote_delivery("node", 7, Ok(serde_json::json!({"mode":"dormant"})));
        assert!(view.send_allowed && view.delivery_mode == "dormant");
        // A stale generation must not change the composer.
        view.remote_delivery("node", 6, Ok(serde_json::json!({"mode":"readOnly"})));
        assert!(view.send_allowed);
    }

    #[test]
    fn progress_updates_map_goal_and_todos() {
        let (mut view, _commands, _reply, _lan) = test_view();
        view.opened_session = Some("s".into());
        view.route = MachineRoute::Local;
        view.apply_progress(Some(serde_json::json!({
            "goal": {"objective": "Ship parity", "status": "active"},
            "todos": [
                {"text": "read history", "status": "completed"},
                {"text": "send message", "status": "inProgress"},
                {"text": "", "status": "pending"}
            ]
        })));
        assert_eq!(view.progress_goal.as_deref(), Some("Ship parity"));
        assert_eq!(view.progress_todos, vec![
            ("read history".to_owned(), "completed".to_owned()),
            ("send message".to_owned(), "inProgress".to_owned()),
        ]);
        view.apply_progress(Some(serde_json::json!({"todos": []})));
        assert!(view.progress_goal.is_none() && view.progress_todos.is_empty());
    }

    #[test]
    fn plan_block_shows_the_goal_above_todos() {
        let (mut view, _commands, _reply, _lan) = test_view();
        view.machine = false;
        view.send_allowed = true;
        view.opened_session = Some("s".into());
        view.apply_progress(Some(serde_json::json!({
            "goal": {"objective": "Ship parity", "status": "active"},
            "todos": [{"text": "alpha", "status": "pending"}]
        })));
        let mut visual = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        visual.draw(|f| view.draw(f, f.area())).unwrap();
        let cells = visual.backend().buffer();
        let rows: Vec<String> = (0..24).map(|y| (0..80).map(|x| cells[(x,y)].symbol()).collect()).collect();
        let goal = rows.iter().position(|row| row.contains("Ship parity")).expect("goal renders");
        let todo = rows.iter().position(|row| row.contains("alpha")).expect("todo renders");
        assert!(goal < todo, "goal must sit above todos");
    }

    #[test]
    fn todo_block_reports_hidden_items() {
        let (mut view, _commands, _reply, _lan) = test_view();
        view.machine = false;
        view.send_allowed = true;
        view.opened_session = Some("s".into());
        let todos: Vec<_> = (0..5).map(|i| serde_json::json!({"text": format!("step {i}"), "status": "pending"})).collect();
        view.apply_progress(Some(serde_json::json!({"todos": todos})));
        let mut visual = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        visual.draw(|f| view.draw(f, f.area())).unwrap();
        let cells = visual.backend().buffer();
        let rows: Vec<String> = (0..24).map(|y| (0..80).map(|x| cells[(x,y)].symbol()).collect()).collect();
        let last = rows.iter().find(|row| row.contains("step 2")).expect("third todo renders");
        assert!(last.contains("+2"), "hidden count missing from: {last}");
    }

    #[test]
    fn todo_block_renders_above_the_composer() {
        let (mut view, _commands, _reply, _lan) = test_view();
        view.machine = false;
        view.send_allowed = true;
        view.opened_session = Some("s".into());
        view.apply_progress(Some(serde_json::json!({"todos": [
            {"text": "read history", "status": "completed"},
            {"text": "send message", "status": "inProgress"}
        ]})));
        let mut visual = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        visual.draw(|f| view.draw(f, f.area())).unwrap();
        let cells = visual.backend().buffer();
        let row_text = |y: u16| (0..80).map(|x| cells[(x,y)].symbol()).collect::<String>();
        let todos_top = view.composer_rect.y.saturating_sub(3);
        assert!(row_text(todos_top).contains("read history"));
        assert!(row_text(todos_top + 1).contains("send message"));
    }

    #[test]
    fn composer_and_forget_confirmation_preserve_draft() {
        let (mut view, commands, reply_tx, _) = test_view();
        view.machine = false;
        view.send_allowed = true;
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        assert!(view.composer_focus && !view.help_shortcut_allowed());
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)));
        view.handle(&Event::Paste("/ draft".into()));
        assert_eq!(view.draft, "?/ draft");
        let mut visual = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        view.draft = "alpha\nbeta".into(); view.draft_cursor = Default::default();
        visual.draw(|f| view.draw(f, f.area())).unwrap();
        let cells = visual.backend().buffer();
        let row_text = |y: u16| (0..80).map(|x| cells[(x,y)].symbol()).collect::<String>();
        assert!(row_text(view.composer_rect.y + 2).contains("alpha"));
        assert!(row_text(view.composer_rect.y + 3).contains("beta"));
        assert_eq!(visual.backend().cursor_position(), Position::new(view.composer_rect.x + 5, view.composer_rect.y + 3));
        let (lines, col) = draft_lines("中a文", 3);
        assert_eq!(lines, ["中a", "文"]); assert_eq!(col, 2);
        view.draft = "?/ draft".into();
        view.pending_send = true;
        let forget = Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        view.handle(&forget); assert!(commands.try_recv().is_err());
        reply_tx.send(Reply::Receipt(view.generation, Ok(serde_json::json!({"receipt":{"state":"not_found"},"pending":{"machineId":"local","sessionId":"s","requestId":"r"}})))).unwrap();
        view.update();
        view.handle(&forget); assert!(commands.try_recv().is_err());
        view.cancel_pending_forget();
        view.handle(&forget); assert!(commands.try_recv().is_err());
        view.handle(&forget);
        assert!(matches!(commands.try_recv(), Ok(Command::Forget(_, scope)) if scope == ["local", "s", "r", "live"]));
        assert_eq!(view.draft, "?/ draft");
        view.pending_send = false;
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!view.composer_focus && view.help_shortcut_allowed());
        view.pick(0);
        assert_eq!(view.draft, "?/ draft");
        assert!(view.pending_status.contains("draft"));
    }
    #[test]
    fn queued_preview_expand_and_check_are_scoped_without_sending() {
        let (mut view,commands,_,_)=test_view();view.machine=false;view.body.clear();view.local_machine_id=Some("m".into());view.opened_session=Some("s".into());view.pending_send=false;
        view.queued_records=vec![serde_json::json!({"pending":{"machineId":"m","sessionId":"s","requestId":"r","text":"中文第一行\nsecond line","createdAtMs":0},"receipt":{"state":"queued","submissionId":"sub"}})];view.queued_total=12;
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(100,30)).unwrap();term.draw(|f|view.draw(f,f.area())).unwrap();
        let visible=|t:&ratatui::Terminal<ratatui::backend::TestBackend>|t.backend().buffer().content().iter().map(|c|c.symbol()).collect::<String>();
        assert!(visible(&term).contains("execution unknown"));assert!(!visible(&term).contains("second line"));assert!(!visible(&term).contains("Submission: sub"));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('b'),KeyModifiers::CONTROL)));term.draw(|f|view.draw(f,f.area())).unwrap();assert!(visible(&term).contains("second line"));assert!(visible(&term).contains("Submission: sub"));assert!(commands.try_recv().is_err());
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('g'),KeyModifiers::CONTROL)));assert!(matches!(commands.try_recv(),Ok(Command::QueueCheck(_,ref m,ref s,ref r)) if m=="m"&&s=="s"&&r=="r"));
        view.pick(0);assert!(view.queued_records.is_empty());
    }
    #[test]
    fn native_queue_options_are_independent_of_history_and_receipt_is_not_completion() {
        let (mut view, _commands, replies, _) = test_view();
        view.machine = false;
        view.local_machine_id = Some("local-machine".into());
        view.opened_session = Some("session-1".into());
        view.generation = 4;
        replies.send(Reply::History(4, None, Err("history unavailable".into()))).unwrap();
        replies.send(Reply::DeliveryOptions(4, "session-1".into(), Ok(serde_json::json!({"sessionId":"session-1","provider":"codex","mode":"nativeQueue","reason":null})))).unwrap();
        view.update();
        assert!(view.send_allowed); assert_eq!(view.delivery_mode, "nativeQueue");
        assert!(view.body.contains("History unavailable"));
        replies.send(Reply::DeliveryOptions(3, "session-1".into(), Ok(serde_json::json!({"sessionId":"session-1","provider":"codex","mode":"live"})))).unwrap();
        view.update(); assert_eq!(view.delivery_mode, "nativeQueue");
        view.pending_send = true; view.draft = "queued text".into();
        replies.send(Reply::Receipt(4, Ok(serde_json::json!({"receipt":{"state":"queued"},"pending":{"machineId":"local-machine","sessionId":"session-1","text":"queued text","transport":"nativeQueue"}})))).unwrap();
        view.update(); assert!(!view.pending_send && view.draft.is_empty());
        assert!(view.pending_status.contains("Queued")); assert!(!view.pending_status.contains("complete"));
    }
    #[test]
    fn visible_machine_statistics_poll_is_bounded_and_scope_safe() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = true; view.machine_sessions = false;
        let now = std::time::Instant::now();
        view.usage_next_refresh = now;
        view.refresh_machine_at(false, now); assert!(commands.try_recv().is_err());
        view.refresh_machine_at(true, now);
        let seq = match commands.try_recv().unwrap() { Command::Usage(seq, false) => seq, _ => panic!("expected passive usage") };
        view.refresh_machine_at(true, now + std::time::Duration::from_secs(60)); assert!(commands.try_recv().is_err());
        view.request_local_usage(true); assert!(commands.try_recv().is_err());
        replies.send(Reply::Usage(seq, Err("offline".into()))).unwrap(); view.update();
        let manual = match commands.try_recv().unwrap() { Command::Usage(seq, true) => seq, _ => panic!("expected deferred manual refresh") };
        view.select_sessions();
        replies.send(Reply::Usage(manual, Err("obsolete".into()))).unwrap(); view.update();
        assert!(!view.machine_body.contains("obsolete"));
        view.machine = true; view.machine_sessions = true;
        view.refresh_machine_at(true, now + std::time::Duration::from_secs(100));
        assert!(!matches!(commands.try_recv(), Ok(Command::Usage(..))));
    }

    #[test]
    fn manual_refresh_after_scope_change_is_not_lost() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = true;
        view.request_local_usage(false);
        let old = match commands.try_recv().unwrap() { Command::Usage(seq, false) => seq, _ => panic!("expected passive usage") };
        view.invalidate_local_usage();
        view.request_local_usage(true);
        assert!(commands.try_recv().is_err());
        replies.send(Reply::Usage(old, Err("obsolete".into()))).unwrap();
        view.update();
        assert!(!view.machine_body.contains("obsolete"));
        assert!(matches!(commands.try_recv(), Ok(Command::Usage(_, true))));
    }

    #[test]
    fn visible_local_history_refreshes_readonly_single_flight_and_keeps_draft() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = false; view.scroll = 0; view.generation = 4;
        view.opened_session = Some("session-1".into()); view.body.clear();
        view.send_allowed = false; view.draft = "unsent draft".into();
        let now = std::time::Instant::now() + std::time::Duration::from_secs(10);
        view.refresh_history_at(false, now); assert!(commands.try_recv().is_err());
        view.refresh_history_at(true, now);
        assert!(matches!(commands.try_recv(), Ok(Command::History(4, ref id, None)) if id == "session-1"));
        view.refresh_history_at(true, now + std::time::Duration::from_secs(20)); assert!(commands.try_recv().is_err());
        replies.send(Reply::History(4, None, Ok(test_page(vec![test_turn("one", "newly persisted answer")])))).unwrap(); view.update();
        assert_eq!(view.history_turns[0]["parts"][0]["text"], "newly persisted answer");
        assert_eq!(view.draft, "unsent draft"); assert!(!view.send_allowed);
        view.set_route(MachineRoute::Lan("other".into()));
        view.refresh_history_at(true, now + std::time::Duration::from_secs(30)); assert!(commands.try_recv().is_err());
    }
    #[test]
    fn reading_older_history_pauses_refresh_and_background_failure_keeps_content() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.body.clear();
        view.opened_session = Some("session-1".into());
        view.history_turns = vec![test_turn("one", "retained history")];
        let now = std::time::Instant::now() + std::time::Duration::from_secs(10);
        view.scroll = 3; view.refresh_history_at(true, now); assert!(commands.try_recv().is_err());
        view.scroll = 0; view.refresh_history_at(true, now); assert!(matches!(commands.try_recv(), Ok(Command::History(_, _, None))));
        replies.send(Reply::History(4, None, Err("offline".into()))).unwrap(); view.update();
        assert!(!view.history_turns.is_empty()); assert!(view.history_refresh_failed); assert!(view.body.is_empty());
        view.refresh_history_at(true, now + std::time::Duration::from_secs(20)); assert!(commands.try_recv().is_err());
    }
    #[test]
    fn history_error_classification_keeps_ordinary_failures_and_clears_revocations() {
        assert!(!history_error_clears_content("HTTP 503: busy"));
        assert!(!history_error_clears_content("HTTP 502: provider unavailable"));
        assert!(!history_error_clears_content("HTTP transport failed (timeout); action outcome is unknown. Inspect owner state before any retry."));
        assert!(!history_error_clears_content("Invalid history page"));
        assert!(history_error_clears_content("HTTP 401: unauthorized"));
        assert!(history_error_clears_content("HTTP 403"));
        assert!(history_error_clears_content("HTTP 404: session not found"));
    }
    #[test]
    fn older_page_transport_failure_keeps_loaded_turns_cursor_and_scroll() {
        let (mut view, _, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.body.clear();
        view.opened_session = Some("session-1".into());
        view.history_turns = vec![test_turn("zero", "older"), test_turn("one", "current")];
        view.history_cursor = Some("c:binding:older".into());
        view.history_has_older_pages = true;
        view.scroll = 3;
        view.history_loading = true;
        replies.send(Reply::History(4, Some("c:binding:older".into()), Err("HTTP 503: busy".into()))).unwrap();
        view.update();
        assert_eq!(view.history_turns.iter().map(|t|t["turnId"].as_str().unwrap()).collect::<Vec<_>>(), ["zero", "one"]);
        assert_eq!(view.history_cursor.as_deref(), Some("c:binding:older"));
        assert_eq!(view.scroll, 3);
        assert!(view.body.is_empty());
        assert!(view.history_refresh_failed);
        assert!(!view.history_loading);
    }
    #[test]
    fn revoked_history_failure_clears_turns_and_cursor() {
        let (mut view, _, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.body.clear();
        view.opened_session = Some("session-1".into());
        view.history_turns = vec![test_turn("zero", "secret")];
        view.history_cursor = Some("c:binding:older".into());
        view.history_loading = true;
        replies.send(Reply::History(4, Some("c:binding:older".into()), Err("HTTP 403: forbidden".into()))).unwrap();
        view.update();
        assert!(view.history_turns.is_empty());
        assert!(view.history_cursor.is_none());
        assert!(!view.body.is_empty());
        assert!(!view.history_refresh_failed);
    }
    #[test]
    fn background_refresh_preserves_explicit_older_pages_and_updates_same_turn() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.scroll = 0; view.body.clear();
        view.opened_session = Some("session-1".into()); view.history_has_older_pages = true;
        view.history_cursor = Some("older-boundary".into());
        view.history_turns = vec![test_turn("zero", "older"), test_turn("one", "partial")];
        view.refresh_history_at(true, std::time::Instant::now() + std::time::Duration::from_secs(10)); let _ = commands.try_recv().unwrap();
        replies.send(Reply::History(4, None, Ok(test_page(vec![test_turn("one", "complete"), test_turn("two", "next")])))).unwrap(); view.update();
        assert_eq!(view.history_turns.iter().map(|t|t["turnId"].as_str().unwrap()).collect::<Vec<_>>(), ["zero", "one", "two"]);
        assert_eq!(view.history_turns[1]["parts"][0]["text"], "complete"); assert_eq!(view.history_cursor.as_deref(), Some("older-boundary"));
    }
    #[test]
    fn terminal_receipt_cannot_overlap_history_or_discard_loaded_older_pages() {
        for older_page_in_flight in [false, true] {
            let (mut view, commands, replies, _) = test_view();
            view.machine = false; view.generation = 4; view.scroll = 0;
            view.local_machine_id = Some("local-machine".into());
            view.opened_session = Some("session-1".into());
            view.history_has_older_pages = true;
            view.history_cursor = Some("old-boundary".into());
            view.history_turns = vec![test_turn("zero", "older"), test_turn("one", "partial")];
            view.history_loading = true;
            view.history_refreshing = !older_page_in_flight;
            let receipt = || Reply::Receipt(4, Ok(serde_json::json!({"receipt":{"state":"terminal","turn":{"status":"completed"}},"pending":{"machineId":"local-machine","sessionId":"session-1","text":"sent","transport":"live"}})));
            replies.send(receipt()).unwrap(); view.update();
            assert!(commands.try_recv().is_err(), "receipt must not issue an overlapping read");
            assert!(view.history_loading);
            let cursor = older_page_in_flight.then(|| "old-boundary".to_owned());
            let turns = if older_page_in_flight { vec![test_turn("minus-one", "earlier")] } else { vec![test_turn("one", "complete")] };
            replies.send(Reply::History(4, cursor, Ok(test_page(turns)))).unwrap(); view.update();
            assert!(!view.history_loading);
            assert!(view.history_turns.iter().any(|t| t["turnId"] == "zero"));
            replies.send(receipt()).unwrap(); view.update();
            assert!(matches!(commands.try_recv(), Ok(Command::History(4, _, None))));
            assert!(view.history_refreshing, "latest read must retain explicitly loaded older pages");
        }
    }
    #[test]
    fn confirmed_receipt_without_a_matching_machine_keeps_draft_and_skips_refresh() {
        for pending_machine in [None, Some("other-machine")] {
            let (mut view, commands, replies, _) = test_view();
            view.machine = false; view.generation = 4;
            view.local_machine_id = Some("local-machine".into());
            view.opened_session = Some("session-1".into());
            view.pending_send = true;
            view.draft = "unsent text".into();
            let mut pending = serde_json::json!({"sessionId":"session-1","text":"sent","transport":"live"});
            if let Some(machine) = pending_machine { pending["machineId"] = serde_json::json!(machine); }
            replies.send(Reply::Receipt(4, Ok(serde_json::json!({"receipt":{"state":"terminal","turn":{"status":"completed"}},"pending":pending})))).unwrap();
            view.update();
            assert!(!view.pending_send, "the send outcome itself is resolved");
            assert_eq!(view.draft, "unsent text", "an unowned receipt must not clear this Session's draft");
            assert!(commands.try_recv().is_err(), "an unowned receipt must not refresh the browsed Session");
        }
    }
    #[test]
    fn composer_click_inserts_and_deletes_at_grapheme_boundaries() {
        let (mut view, _, _, _) = test_view();
        view.machine = false; view.send_allowed = true; view.draft = "a中b".into();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        let x = view.composer_rect.x + 2; let y = view.composer_rect.y + 2;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE }));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE)));
        assert_eq!(view.draft, "aX中b");
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE)));
        assert_eq!(view.draft, "aXb");
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        assert_eq!(terminal.backend().cursor_position(), Position::new(x + 1, y));
    }
    #[test]
    fn stream_denial_fences_old_history_and_preserves_pending_identity() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.opened_session = Some("s".into());
        view.history_turns = vec![test_turn("one", "private")]; view.options.config = serde_json::json!({"inputConfig":{"model":{"current":"private"}}});
        view.pending_send = true; view.pending_scope = Some(["m".into(), "s".into(), "request".into(), "live".into()]);
        view.draft = "unsent".into(); view.deny_session_stream();
        assert_eq!(view.generation, 5); assert!(view.history_turns.is_empty()); assert!(view.options.config.is_null());
        assert_eq!(view.pending_scope.as_ref().unwrap()[2], "request"); assert!(view.pending_send); assert!(view.draft.is_empty());
        assert!(view.drafts.values().any(|d| d == "unsent"));
        replies.send(Reply::History(4, None, Ok(test_page(vec![test_turn("late", "private")])))).unwrap(); view.update();
        assert!(view.history_turns.is_empty()); assert!(commands.try_recv().is_err());
        view.refresh_session_stream(true); assert!(view.session_stream.is_none());
    }
    fn draw_history_ready(terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>, view: &mut LocalView) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            terminal.draw(|f| view.draw(f, f.area())).unwrap();
            if view.history_prepared_key.is_some() && view.history_prepared_key == view.history_requested_key && !view.history_cache_dirty { return; }
            assert!(std::time::Instant::now() < deadline, "history preparation timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    #[test]
    fn continuous_revisions_allow_baseline_then_catch_up_without_crossing_scope() {
        use std::sync::{Arc, Mutex, mpsc};
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let release_rx = Arc::new(Mutex::new(release_rx));
        let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let gate = Arc::clone(&release_rx); let once = Arc::clone(&first);
        let hook = Arc::new(move || { if once.swap(false, std::sync::atomic::Ordering::SeqCst) { entered_tx.send(()).unwrap(); gate.lock().unwrap().recv().unwrap(); } });
        let (mut view, _, _, _) = test_view(); view.machine=false; view.opened_session=Some("one".into());
        view.history_rect=Rect::new(0,0,60,20); view.history_prepare=crate::tui_history_prepare::HistoryPrepare::with_hook(hook);
        view.history_turns=vec![test_turn("one","baseline")];
        assert!(!view.ensure_history_cache()); entered_rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        let baseline = view.history_requested_key.clone().unwrap();
        for n in 1..=5 { view.history_turns=vec![test_turn("one",&format!("latest {n}"))]; view.history_cache_dirty=true; assert!(!view.ensure_history_cache()); assert_eq!(view.history_requested_key.as_ref(),Some(&baseline)); }
        release_tx.send(()).unwrap();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
        while view.history_prepared_key.is_none() { view.ensure_history_cache(); assert!(std::time::Instant::now()<deadline); std::thread::sleep(std::time::Duration::from_millis(1)); }
        assert_eq!(view.history_prepared_key.as_ref(),Some(&baseline));
        assert!(view.history_rendered.as_ref().unwrap().text.lines.iter().map(|line|line.to_string()).collect::<String>().contains("baseline"));
        while !view.ensure_history_cache() { assert!(std::time::Instant::now()<deadline); std::thread::sleep(std::time::Duration::from_millis(1)); }
        assert_eq!(view.history_prepared_key.as_ref().unwrap().revision,view.history_revision);
        assert!(view.history_rendered.as_ref().unwrap().text.lines.iter().map(|line|line.to_string()).collect::<String>().contains("latest 5"));
        view.opened_session=Some("other".into()); view.history_turns=vec![test_turn("other","other session")]; view.history_cache_dirty=true;
        assert!(!view.ensure_history_cache()); assert!(view.history_rendered.is_none());
        while !view.ensure_history_cache() { assert!(std::time::Instant::now()<deadline); std::thread::sleep(std::time::Duration::from_millis(1)); }
        assert!(view.history_rendered.as_ref().unwrap().text.lines.iter().map(|line|line.to_string()).collect::<String>().contains("other session"));
    }
    #[test]
    fn blocked_old_scope_job_cannot_publish_after_target_switch() {
        use std::sync::{Arc, Mutex, mpsc};
        let (entered_tx, entered_rx)=mpsc::sync_channel(1); let (release_tx,release_rx)=mpsc::sync_channel(1);
        let gate=Arc::new(Mutex::new(release_rx)); let once=Arc::new(std::sync::atomic::AtomicBool::new(true));
        let hook=Arc::new(move || { if once.swap(false,std::sync::atomic::Ordering::SeqCst) { entered_tx.send(()).unwrap(); gate.lock().unwrap().recv().unwrap(); } });
        let (mut view,_,_,_)=test_view(); view.machine=false; view.history_rect=Rect::new(0,0,60,20);
        view.history_prepare=crate::tui_history_prepare::HistoryPrepare::with_hook(hook);
        view.opened_session=Some("old".into()); view.history_turns=vec![test_turn("one","old private")];
        assert!(!view.ensure_history_cache()); entered_rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        view.opened_session=Some("new".into()); view.history_turns=vec![test_turn("two","new content")]; view.history_cache_dirty=true;
        assert!(!view.ensure_history_cache()); assert!(view.history_rendered.is_none());
        release_tx.send(()).unwrap();
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
        while !view.ensure_history_cache() { assert!(std::time::Instant::now()<deadline); std::thread::sleep(std::time::Duration::from_millis(1)); }
        let text=view.history_rendered.as_ref().unwrap().text.lines.iter().map(|line|line.to_string()).collect::<String>();
        assert!(text.contains("new content")); assert!(!text.contains("old private"));
        assert!(view.history_prepared_key.as_ref().unwrap().scope.contains("new"));
    }
    #[test]
    fn scrolled_resize_then_partial_anchors_using_old_layout_width() {
        let (mut view, _, _, _) = test_view(); view.machine=false; view.opened_session=Some("s".into());
        view.history_turns=vec![test_turn("one", &(0..40).map(|i|format!("long line {i}\n\n")).collect::<String>())];
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        draw_history_ready(&mut term,&mut view); view.scroll=3;
        let old_width=view.history_rendered.as_ref().unwrap().width();
        view.history_rect.width=view.history_rect.width.saturating_sub(10);
        assert_ne!(old_width,crate::tui_layout::object_title_inner(view.history_rect).width);
        view.stream_turns=vec![test_turn("one","updated")]; view.overlay_stream_turns();
        assert!(view.history_anchor.is_some());
    }
    #[test]
    fn history_jobs_fence_scope_and_resize_before_hit_testing() {
        let (mut view, _, _, _) = test_view(); view.machine=false; view.scroll=0;
        view.opened_session=Some("first".into()); view.local_machine_id=Some("machine-a".into());
        view.history_turns=vec![test_turn("one", "first secret")];
        let mut terminal=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        draw_history_ready(&mut terminal,&mut view);
        assert!(terminal.backend().buffer().content().iter().map(|c|c.symbol()).collect::<String>().contains("first secret"));
        view.opened_session=Some("second".into()); view.local_machine_id=Some("machine-b".into());
        view.history_turns=vec![test_turn("two", "second text")]; view.history_cache_dirty=true;
        terminal.draw(|f|view.draw(f,f.area())).unwrap();
        assert!(!terminal.backend().buffer().content().iter().map(|c|c.symbol()).collect::<String>().contains("first secret"));
        draw_history_ready(&mut terminal,&mut view);
        assert!(terminal.backend().buffer().content().iter().map(|c|c.symbol()).collect::<String>().contains("second text"));
        let old_key=view.history_prepared_key.clone();
        terminal.backend_mut().resize(50,24); terminal.autoresize().unwrap(); terminal.draw(|f|view.draw(f,f.area())).unwrap();
        assert_ne!(view.history_requested_key,old_key);
        view.deny_session_stream();
        assert!(view.history_rendered.is_none() && view.history_prepared_key.is_none() && view.history_requested_key.is_none());
    }
    #[test]
    fn stream_turn_overlay_replaces_matching_turn_without_duplicate() {
        let (mut view, _, _, _) = test_view();
        view.history_turns = vec![test_turn("one", "old"), test_turn("two", "previous")];
        view.stream_turns = vec![test_turn("two", "new"), test_turn("three", "latest")];
        view.overlay_stream_turns();
        assert_eq!(view.history_turns.iter().map(|t| t["turnId"].as_str().unwrap()).collect::<Vec<_>>(), ["one", "two", "three"]);
        assert_eq!(view.history_turns[1]["parts"][0]["text"], "new");
        assert!(view.history_cache_dirty, "changed turns schedule a new revision");
        view.overlay_stream_turns();
        assert_eq!(view.history_turns.len(), 3);
    }
    #[test]
    fn long_history_scroll_can_reach_beyond_u16_limit() {
        let (mut view, _, _, _) = test_view(); view.machine = false; view.body.clear(); view.scroll = 0;
        let mut text = "line\n".repeat(70_000); text.push_str("last-line-marker");
        view.history_turns = vec![serde_json::json!({"turnId":"one","sessionId":"s","parts":[{"type":"toolCall","callId":"large-output","name":"read","status":"completed","output":text}]})];
        view.history_cache_dirty = true;
        view.transcript_state.toggle_all();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        draw_history_ready(&mut terminal, &mut view);
        assert!(view.history_bottom > usize::from(u16::MAX));
        let bottom = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();
        assert!(bottom.contains("last-line-marker"));
        view.scroll = view.history_bottom;
        draw_history_ready(&mut terminal, &mut view);
        let top = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();
        assert!(!top.contains("last-line-marker"));
    }
    #[test]
    fn history_click_and_f3_change_visible_details() {
        let (mut view, _, _, _) = test_view(); view.machine = false; view.scroll = 0;
        view.history_turns = vec![serde_json::json!({"turnId":"one","parts":[{"type":"reasoning","text":"visible thought"}]})];
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        draw_history_ready(&mut terminal, &mut view);
        let visible = |t: &ratatui::Terminal<ratatui::backend::TestBackend>| t.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>();
        assert!(!visible(&terminal).contains("visible thought"));
        let inner = crate::tui_layout::object_title_inner(view.history_rect);
        let thought_row = (inner.y..inner.bottom()).find(|&y| (inner.x..inner.right()).map(|x| terminal.backend().buffer()[(x,y)].symbol()).collect::<String>().contains("Thinking")).expect("collapsed reasoning is visible in the history body");
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: inner.x, row: thought_row, modifiers: KeyModifiers::NONE }));
        draw_history_ready(&mut terminal, &mut view); assert!(visible(&terminal).contains("visible thought"));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE)));
        draw_history_ready(&mut terminal, &mut view); assert!(visible(&terminal).contains("visible thought"));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE)));
        draw_history_ready(&mut terminal, &mut view); assert!(!visible(&terminal).contains("visible thought"));
    }
    #[test]
    fn history_click_respects_wrapped_notice_and_body_override() {
        let (mut view, _, _, _) = test_view(); view.machine = false; view.scroll = 0;
        view.history_turns = vec![serde_json::json!({"turnId":"one","parts":[{"type":"reasoning","text":"visible thought"}]})];
        view.pending_status = "pending status ".repeat(12);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        draw_history_ready(&mut terminal, &mut view);
        let inner = crate::tui_layout::object_title_inner(view.history_rect);
        let find_thinking = |t: &ratatui::Terminal<ratatui::backend::TestBackend>| (inner.y..inner.bottom()).find(|&y| (inner.x..inner.right()).map(|x| t.backend().buffer()[(x,y)].symbol()).collect::<String>().contains("Thinking"));
        let click = |row| Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: inner.x, row, modifiers: KeyModifiers::NONE });
        let thought_row = find_thinking(&terminal).expect("wrapped notice and thinking are visible");
        assert!(thought_row > inner.y + 1);
        view.handle(&click(inner.y));
        draw_history_ready(&mut terminal, &mut view);
        assert!(!terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>().contains("visible thought"));
        view.handle(&click(thought_row));
        draw_history_ready(&mut terminal, &mut view);
        assert!(terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>().contains("visible thought"));
        view.body = "History unavailable".into();
        view.handle(&click(thought_row));
        view.body.clear();
        draw_history_ready(&mut terminal, &mut view);
        assert!(terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>().contains("visible thought"));
    }
    #[test]
    fn provider_legend_fits_and_stays_outside_session_list() {
        let (mut view, _, _, _) = test_view(); view.machine = false;
        let rows = ["codex", "claude-code", "cursor", "opencode"].iter().enumerate().map(|(i, provider)| SessionRow { id:i.to_string(), title:"Task".into(), project:"/p".into(), provider:(*provider).into(), updated_at:String::new() }).collect();
        view.inventory=Some(LocalInventory { machine_id:"m".into(), machine_name:"Local".into(), stale:false, rows });
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        draw_history_ready(&mut terminal, &mut view);
        let text = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect::<String>();
        for name in ["Codex", "Claude", "Cursor", "OpenCode"] { assert!(text.contains(name), "missing {name}"); }
        assert!(view.rects[2].bottom() < 24);
        assert_eq!(provider_label("claude-code"), "Claude");
    }
    #[test]
    fn machine_session_count_is_on_tab_and_title_is_inset() {
        let (mut view, _, _, _) = test_view();
        view.machine_sessions=true;
        view.inventory=Some(LocalInventory { machine_id:"m".into(), machine_name:"Local".into(), stale:false, rows:vec![] });
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(100,24)).unwrap();
        term.draw(|f| view.draw(f,f.area())).unwrap();
        let b=term.backend().buffer();
        let tab=(0..100).map(|x|b[(x,view.view_switch_rect.y)].symbol()).collect::<String>();
        assert!(tab.contains("Sessions · 0 loaded"));
        assert!(view.node_rect.x > view.history_rect.x);
        let content=(0..100).map(|x|b[(x,view.history_rect.y)].symbol()).collect::<String>();
        assert!(!content.contains("Sessions"));
        assert!(view.group_toggle_rect.y == view.history_rect.y);
    }
    fn test_turn(id: &str, body: &str) -> serde_json::Value { serde_json::json!({"turnId":id,"sessionId":"s","turnNumber":1,"status":"completed","createdAt":"","parts":[{"type":"text","text":body}]}) }
    fn test_page(turns: Vec<serde_json::Value>) -> serde_json::Value { serde_json::json!({"turns":turns,"nextCursor":null,"capabilities":{"readHistory":true,"sendMessage":false}}) }
    #[test]
    fn history_refresh_append_and_prepend_preserve_viewport() {
        let (mut view, _, replies, _) = test_view(); view.machine=false; view.generation=4; view.body.clear(); view.scroll=0;
        let first = test_turn("one", &(0..30).map(|i| format!("line {i}\n\n")).collect::<String>());
        view.history_turns=vec![first.clone()];
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();draw_history_ready(&mut term, &mut view);
        let old_top=(1..view.history_bottom).find(|&row| view.history_rendered.as_ref().unwrap().anchor_at(row).is_some()).unwrap();
        view.scroll=view.history_bottom-old_top;
        let old_anchor=view.history_rendered.as_ref().unwrap().anchor_at(old_top).unwrap();
        let added=test_turn("two", &(0..10).map(|i|format!("added {i}\n\n")).collect::<String>());
        replies.send(Reply::History(4,None,Ok(test_page(vec![first.clone(),added])))).unwrap();view.update();draw_history_ready(&mut term,&mut view);
        assert_eq!(view.history_bottom-view.scroll,old_top);
        let before_scroll=view.scroll;
        replies.send(Reply::History(4,Some("older".into()),Ok(test_page(vec![test_turn("zero","previous\nprevious")])))).unwrap();view.update();draw_history_ready(&mut term,&mut view);
        assert_eq!(view.scroll,before_scroll); assert_eq!(view.history_turns[0]["turnId"],"zero");
        let new_top=view.history_bottom-view.scroll;
        assert_eq!(view.history_rendered.as_ref().unwrap().anchor_at(new_top), Some(old_anchor));
    }
    #[test]
    fn history_f3_keeps_absolute_top_and_error_clears_old_turns() {
        let (mut view, _, replies, _) = test_view();view.machine=false;view.generation=4;view.body.clear();
        view.history_turns=vec![serde_json::json!({"turnId":"one","parts":[{"type":"reasoning","text":(0..40).map(|i|format!("thought {i}\n")).collect::<String>()},{"type":"text","text":"end"}]})];
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();draw_history_ready(&mut term,&mut view);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::F(8),KeyModifiers::NONE)));draw_history_ready(&mut term,&mut view);
        view.scroll=view.history_bottom.saturating_sub(3);let top=view.history_bottom-view.scroll;
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::F(8),KeyModifiers::NONE)));draw_history_ready(&mut term,&mut view);
        assert_eq!(view.history_bottom-view.scroll, top.min(view.history_bottom));
        replies.send(Reply::History(4,None,Err("offline".into()))).unwrap();view.update();assert!(view.history_turns.is_empty());assert!(!view.body.contains("offline"));assert_eq!(view.diagnostic,"offline");
        view.history_turns=vec![test_turn("stale","old")];view.pick(0);assert!(view.history_turns.is_empty());
    }
    #[test]
    fn older_history_supports_scroll_and_click_without_duplicate_request() {
        let (mut view, commands, _, _) = test_view();
        view.machine = false;
        view.opened_session = Some("session-1".into());
        view.history_cursor = Some("older".into());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        view.history_bottom = 0;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::ScrollUp, column: view.history_rect.x + 1, row: view.history_rect.y + 1, modifiers: KeyModifiers::NONE }));
        assert!(matches!(commands.try_recv(), Ok(Command::History(_, ref id, Some(ref cursor))) if id == "session-1" && cursor == "older"));
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::ScrollUp, column: view.history_rect.x + 1, row: view.history_rect.y + 1, modifiers: KeyModifiers::NONE }));
        assert!(commands.try_recv().is_err());
        view.history_loading = false;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: view.load_more_rect.x, row: view.load_more_rect.y, modifiers: KeyModifiers::NONE }));
        assert!(matches!(commands.try_recv(), Ok(Command::History(_, _, Some(_)))));
        view.history_loading = false;
        view.history_cursor = None;
        view.send_allowed = false;
    }
    #[test]
    fn machine_sessions_stay_on_machine_and_mouse_opens_the_selected_id() {
        let (mut view, _commands, _, _) = test_view();
        view.inventory = Some(LocalInventory { machine_id: "local".into(), machine_name: "Local".into(), stale: false, rows: vec![
            SessionRow { id: "first".into(), title: "First".into(), project: "/project".into(), provider: "codex".into(), updated_at: String::new() },
            SessionRow { id: "second".into(), title: "Second".into(), project: "/project".into(), provider: "codex".into(), updated_at: String::new() },
        ] });
        view.open_machine_sessions();
        assert!(view.machine && view.machine_sessions);
        for (width, height) in [(80,24), (120,40), (158,48)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width,height)).unwrap();
            term.draw(|f| view.draw(f,f.area())).unwrap();
            assert_eq!(view.machine_list_rect.width, crate::tui_layout::sidebar_width(width));
            let first = view.machine_session_hits.iter().find(|(_, index)| *index == 1).unwrap().0;
            let second = view.machine_session_hits.iter().find(|(_, index)| *index == 2).unwrap().0;
            if width == 80 { assert_eq!(first.x, second.x); } else { assert_ne!(first.x, second.x); }
        }
        let pos = view.machine_session_hits.iter().find(|(_, index)| *index == 2).unwrap().0;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: pos.x, row: pos.y, modifiers: KeyModifiers::NONE }));
        assert_eq!(view.opened_session.as_deref(), Some("second"));
        assert!(!view.machine);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(view.machine && view.machine_sessions);
    }
    #[test]
    fn machine_groups_interleaved_providers_and_follows_keyboard_selection() {
        let (mut view, _, _, _) = test_view();
        let rows: Vec<_> = (0..40).map(|i| SessionRow { id: format!("{i}"), title: format!("Task {i}"), project: "/project".into(), provider: if i % 2 == 0 { "codex" } else { "claude" }.into(), updated_at: String::new() }).collect();
        let groups = session_groups(&rows, "", &std::collections::HashSet::new(), true, None);
        let names: Vec<_> = groups.iter().filter_map(|v| if let SessionItem::Row(r) = v { Some(r.provider.as_str()) } else { None }).collect();
        assert_eq!(names.windows(2).filter(|pair| pair[0] != pair[1]).count(), 39);
        view.inventory = Some(LocalInventory { machine_id: "local".into(), machine_name: "Local".into(), stale: false, rows });
        view.open_machine_sessions();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        for _ in 0..30 { view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))); term.draw(|f| view.draw(f, f.area())).unwrap(); }
        assert!(view.machine_scroll > 0);
        assert!(view.machine_session_hits.iter().any(|(_, index)| *index == view.selected));
    }
    #[test]
    fn session_sidebar_actions_and_machine_group_toggle_are_clickable() {
        let (mut view, _, _, _) = test_view();
        view.machine = false;
        view.inventory = Some(LocalInventory { machine_id: "local".into(), machine_name: "Local".into(), stale: false, rows: vec![
            SessionRow { id: "one".into(), title: "First".into(), project: "/p".into(), provider: "codex".into(), updated_at: String::new() },
            SessionRow { id: "two".into(), title: "Second".into(), project: "/q".into(), provider: "claude".into(), updated_at: String::new() },
        ] });
        for (width, height) in [(80,24), (120,40), (158,48)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width,height)).unwrap();
            term.draw(|f| view.draw(f,f.area())).unwrap();
            let visible: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
            assert!(visible.contains("[Create]"));
            assert!(visible.contains("[All Sessions]"));
            assert!(!visible.contains("Search"));
            assert!(view.create_rect.right() <= view.view_switch_rect.x);
            assert!(view.view_switch_rect.right() <= view.history_rect.x);
        }
        let route = view.route.clone();
        let rect = view.view_switch_rect;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind:MouseEventKind::Down(MouseButton::Left), column:rect.x, row:rect.y, modifiers:KeyModifiers::NONE }));
        assert!(matches!(view.take_action(), Some(LocalAction::OpenMachineSessions)));
        view.open_machine_sessions();
        assert_eq!(view.route, route);
        view.toggle_all_projects();
        assert_eq!(view.collapsed_projects.len(),2);
        assert_eq!(view.selected,0);
        view.toggle_all_projects();
        assert!(view.collapsed_projects.is_empty());
    }
    #[test]
    fn session_machine_picker_and_long_title_keep_controls_visible() {
        let (mut view, _, _, _) = test_view();
        view.machine = false;
        view.inventory = Some(LocalInventory { machine_id: "local".into(), machine_name: "This Mac".into(), stale: false, rows: vec![] });
        view.opened_title = "A very long session 标题 ".repeat(12);
        view.history_cursor = Some("older".into());
        for (width, height) in [(80, 24), (120, 40), (158, 48)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            term.draw(|f| view.draw(f, f.area())).unwrap();
            assert_eq!(view.node_rect.height, 1);
            let line: String = (0..width).map(|x| term.backend().buffer()[(x, view.history_rect.y)].symbol()).collect();
            assert!(line.contains("Older · Ctrl-O"), "{line}");
            assert!(line.contains('…'), "{line}");
            assert!(view.load_more_rect.x > view.history_rect.x + 1);
        }
        let point = view.node_rect;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: point.x + 1, row: point.y, modifiers: KeyModifiers::NONE }));
        assert!(view.picker);
    }
    #[test]
    fn picker_switch_requires_saved_draft_and_cloud_is_explicit() {
        let (mut view, _, _, _) = test_view();
        view.machine = false; view.draft = "草稿".into(); view.nodes_loaded = false;
        let route = view.route.clone(); view.open_picker(); view.pick(1);
        assert_eq!(view.route, route); assert_eq!(view.draft, "草稿");
        assert!(view.take_action().is_none());
        view.draft.clear(); view.pick(1);
        assert!(matches!(view.take_action(), Some(LocalAction::NeedCloud)));
        assert_eq!(view.route, route);
    }
    fn two_session_inventory(view: &mut LocalView) {
        let row = |id: &str, updated: &str| SessionRow { id: id.into(), title: id.into(), project: "/p".into(), provider: "codex".into(), updated_at: updated.into() };
        view.inventory = Some(LocalInventory { machine_id: "m".into(), machine_name: "Local".into(), stale: false, rows: vec![row("s1","2026-01-02T00:00:00Z"), row("s2","2026-01-01T00:00:00Z")] });
    }
    fn select_session(view: &mut LocalView, id: &str) {
        let index = {
            let rows = &view.inventory.as_ref().unwrap().rows;
            session_groups(rows, "", &view.collapsed_projects, false, None)
                .iter()
                .position(|item| matches!(item, SessionItem::Row(row) if row.id == id))
                .unwrap()
        };
        view.selected = index;
    }
    #[test]
    fn pending_receipt_failure_keeps_scope_and_allows_readonly_browsing() {
        let (mut view, commands, replies, _) = test_view();
        view.machine = false; view.generation = 4; view.local_machine_id = Some("m".into());
        two_session_inventory(&mut view);
        view.opened_session = Some("s1".into());
        view.pending_send = true;
        view.pending_scope = Some(["m".into(), "s1".into(), "r1".into(), "live".into()]);
        view.draft = "unsent tail".into();
        replies.send(Reply::Receipt(4, Err("HTTP transport failed (timeout)".into()))).unwrap();
        view.update();
        assert!(view.pending_send, "an unknown outcome stays pending");
        assert_eq!(view.forget_scope.as_ref().and_then(|s| s.get(2)).map(String::as_str), Some("r1"));

        select_session(&mut view, "s2");
        view.open_selected();
        assert_eq!(view.opened_session.as_deref(), Some("s2"));
        assert!(view.draft.is_empty(), "the draft must not follow the reader");

        select_session(&mut view, "s1");
        view.open_selected();
        assert_eq!(view.opened_session.as_deref(), Some("s1"));
        assert_eq!(view.draft, "unsent tail", "the original draft comes back with its Session");

        while let Ok(command) = commands.try_recv() {
            assert!(!matches!(command, Command::Send(..)), "an unknown receipt must never resend");
        }
    }
    #[test]
    fn receipt_check_uses_the_pending_scope_not_the_browsed_session() {
        let (mut view, commands, _, _) = test_view();
        view.generation = 2;
        view.local_machine_id = Some("current-machine".into());
        view.opened_session = Some("other-session".into());
        view.pending_send = true;
        view.pending_scope = Some(["orig-machine".into(), "s1".into(), "r1".into(), "live".into()]);
        view.check_receipt();
        match commands.try_recv() {
            Ok(Command::Receipt(generation, machine)) => { assert_eq!(generation, 2); assert_eq!(machine, "orig-machine"); }
            _ => panic!("expected a receipt check for the original pending machine"),
        }
        assert_eq!(view.forget_scope.as_ref().and_then(|s| s.first()).map(String::as_str), Some("orig-machine"));
    }
    #[test]
    fn confirmed_receipt_clears_pending_scope_and_parked_draft() {
        let (mut view, _, replies, _) = test_view();
        view.machine = false; view.generation = 4;
        view.local_machine_id = Some("m".into());
        view.opened_session = Some("s1".into());
        view.pending_send = true;
        view.pending_scope = Some(["m".into(), "s1".into(), "r1".into(), "live".into()]);
        view.draft = "parked text".into();
        view.drafts.insert(LocalView::draft_key("local:m", "s1"), "parked text".into());
        replies.send(Reply::Receipt(4, Ok(serde_json::json!({"receipt":{"state":"terminal","turn":{"status":"completed"}},"pending":{"machineId":"m","sessionId":"s1","requestId":"r1","text":"parked text","transport":"live"}})))).unwrap();
        view.update();
        assert!(!view.pending_send);
        assert!(view.pending_scope.is_none());
        assert!(view.drafts.is_empty());
        assert!(view.draft.is_empty());
    }
    #[test]
    fn two_machines_with_the_same_session_id_do_not_share_drafts() {
        let (mut view, commands, _, _) = test_view();
        view.machine = false; view.generation = 4;
        view.local_machine_id = Some("m1".into());
        two_session_inventory(&mut view);
        view.opened_session = Some("s1".into());
        view.pending_send = true;
        view.draft = "local draft".into();
        view.stash_draft();
        assert!(view.draft.is_empty());

        // The same native Session id on another machine starts empty.
        view.set_route(MachineRoute::Lan("peer".into()));
        view.opened_session = None;
        select_session(&mut view, "s1");
        view.open_selected();
        assert_eq!(view.opened_session.as_deref(), Some("s1"));
        assert!(view.draft.is_empty(), "another machine must not receive this draft");

        // Returning to the original machine restores its own text.
        view.set_route(MachineRoute::Local);
        view.opened_session = None;
        select_session(&mut view, "s1");
        view.open_selected();
        assert_eq!(view.draft, "local draft");

        while let Ok(command) = commands.try_recv() {
            assert!(!matches!(command, Command::Send(..)), "browsing must never send");
        }
    }
    #[test]
    fn receipt_completion_keeps_other_text_and_other_machines_drafts() {
        let (mut view, _, replies, _) = test_view();
        view.machine = false; view.generation = 4;
        view.local_machine_id = Some("m1".into());
        view.opened_session = Some("s1".into());
        view.pending_send = true;
        view.pending_scope = Some(["m1".into(), "s1".into(), "r1".into(), "live".into()]);
        view.draft = "different unsent".into();
        view.drafts.insert(LocalView::draft_key("local:m1", "s1"), "other parked text".into());
        view.drafts.insert(LocalView::draft_key("lan:peer", "s1"), "parked text".into());
        replies.send(Reply::Receipt(4, Ok(serde_json::json!({"receipt":{"state":"terminal","turn":{"status":"completed"}},"pending":{"machineId":"m1","sessionId":"s1","requestId":"r1","text":"parked text","transport":"live"}})))).unwrap();
        view.update();
        assert_eq!(view.draft, "different unsent", "unsent text that was never sent is kept");
        assert_eq!(view.drafts.len(), 2, "neither the other text nor the other machine is cleared");
        assert!(view.drafts.contains_key(&LocalView::draft_key("local:m1", "s1")));
        assert!(view.drafts.contains_key(&LocalView::draft_key("lan:peer", "s1")));
    }
    #[test]
    fn pending_picker_switch_and_return_keeps_the_draft() {
        let (mut view, commands, _, _) = test_view();
        view.machine = false; view.generation = 4;
        view.local_machine_id = Some("m1".into());
        two_session_inventory(&mut view);
        view.opened_session = Some("s1".into());
        view.pending_send = true;
        view.draft = "keep me".into();
        view.lan_peers = vec!["peer".into()];
        view.picker = true;
        view.pick(1);
        assert!(matches!(view.route, MachineRoute::Lan(_)));
        assert!(view.draft.is_empty());
        view.pick(0);
        assert_eq!(view.route, MachineRoute::Local);
        two_session_inventory(&mut view);
        select_session(&mut view, "s1");
        view.open_selected();
        assert_eq!(view.draft, "keep me");
        while let Ok(command) = commands.try_recv() {
            assert!(!matches!(command, Command::Send(..)), "switching machines must never send");
        }
    }
    #[test]
    fn composer_click_focus_uses_live_rect_after_resize_and_preserves_cjk_paste() {
        let (mut view, commands, _, _) = test_view();
        view.machine = false; view.send_allowed = true; view.body.clear(); view.draft = "中文".into();
        for (width, height) in [(80,24),(120,40),(158,48)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width,height)).unwrap();
            term.draw(|f| view.draw(f,Rect::new(0,3,width,height-3))).unwrap();
            let input=view.composer_rect; assert!(input.y>=3 && input.width>2 && input.height>=3);
            let buf = term.backend().buffer();
            assert_eq!(view.history_rect.bottom() + 1, input.y);
            let context_y = input.bottom() - 1;
            let context: String = (input.x + 1..input.right() - 1).map(|x| buf[(x, context_y)].symbol()).collect();
            assert!(context.contains("Context"), "{context}");
            assert_eq!(buf[(input.x + 1, context_y)].bg, buf[(input.x + 1, input.y + 1)].bg);
            assert_ne!(buf[(input.x + 1, input.y - 1)].bg, buf[(input.x + 1, input.y + 1)].bg);
            for (x,y) in [(input.x+1,input.y+1),(input.right()-2,input.bottom()-2),(input.x,input.y)] {
                view.composer_focus=false;
                view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind:MouseEventKind::Down(MouseButton::Left), column:x,row:y,modifiers:KeyModifiers::NONE }));
                assert!(view.composer_focus, "width {width}, click {x},{y}, rect {input:?}");
            }
            view.handle(&Event::Paste("输入中文".into()));
            assert!(view.draft.ends_with("输入中文"));
            assert!(!view.pending_send);
            assert!(!matches!(commands.try_recv(),Ok(Command::Send(..))));
        }
        view.composer_focus=true;
        let outside=view.history_rect;
        view.handle(&Event::Mouse(crossterm::event::MouseEvent { kind:MouseEventKind::Down(MouseButton::Left), column:outside.x,row:outside.y,modifiers:KeyModifiers::NONE }));
        assert!(!view.composer_focus);
    }
    #[test]
    fn machine_tabs_are_readable_and_separated_at_80_columns() {
        let (mut view, _, _, _) = test_view();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        for sessions in [false, true] {
            view.machine_sessions = sessions;
            term.draw(|f| view.draw(f, f.area())).unwrap();
            let buf = term.backend().buffer();
            let line = (0..80).map(|x| buf[(x, 1)].symbol()).collect::<String>();
            assert!(line.contains("Statistics"), "{line}");
            assert!(line.contains("Sessions"), "{line}");
            assert!(line.contains("Statistics  Sessions"), "{line}");
        }
    }
    #[test]
    fn machine_mouse_scroll_and_refresh_use_machine_state() {
        let (mut view, commands, replies, lan_tx) = test_view();
        let backend = ratatui::backend::TestBackend::new(40, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert_eq!(view.machine_cursor, 1);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        assert!(!view.machine_focus);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)));
        assert_eq!(view.machine_cursor, 1);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)));
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)));
        assert_eq!(view.machine_cursor, 0);
        view.open_picker();
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert_eq!(view.picker_selected, 1);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        assert!(matches!(view.action.take(), Some(LocalAction::NeedCloud)));
        let event = Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: view.history_rect.x + 1,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        view.handle(&event);
        assert_eq!(view.machine_scroll, 3);
        assert_eq!(view.scroll, 7);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)));
        assert!(view.machine && view.machine_sessions);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)));
        assert!(view.machine && !view.machine_sessions);
        while commands.try_recv().is_ok() {}
        if let Some((seq, _)) = view.usage_inflight {
            replies.send(Reply::Usage(seq, Err("offline".into()))).unwrap();
            view.update();
        }
        view.machine_usage = Some(vec![crate::tui_machine::UsageRow::Metric { label: "CPU".into(), ratio: 0.42, value: "42.0%".into() }]);
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        let shown: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
        assert!(shown.contains("42.0%"));
        let refresh = Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        view.handle(&refresh);
        assert!(view.machine_usage.is_none());
        assert!(matches!(commands.try_recv(), Ok(Command::Usage(_, true))));
        view.set_route(MachineRoute::Server("node-a".into()));
        view.generation = 7;
        let empty = serde_json::json!({"sessions":[],"nextCursor":"next","sourceComplete":false,"transportStale":true});
        view.remote_inventory("node-b", 7, Ok(empty.clone()), false);
        assert!(view.inventory.is_none());
        view.remote_inventory("node-a", 6, Ok(empty.clone()), false);
        assert!(view.inventory.is_none());
        view.remote_inventory("node-a", 7, Ok(empty), false);
        assert!(view.body.contains("Transport is stale"));
        assert_eq!(view.remote_cursor.as_deref(), Some("next"));
        view.machine = false;
        view.machine_sessions = true;
        let load = Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Char('m'),
            KeyModifiers::NONE,
        ));
        view.handle(&load);
        view.handle(&load);
        assert!(
            matches!(view.take_action(),Some(LocalAction::Inventory(ref node,Some(ref cursor),7)) if node=="node-a" && cursor=="next")
        );
        assert!(view.take_action().is_none());
        view.remote_loading = false;
        let refresh = Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::NONE,
        ));
        view.handle(&refresh);
        assert!(
            matches!(view.take_action(),Some(LocalAction::Inventory(ref node,None,8)) if node=="node-a")
        );
        view.handle(&load);
        assert!(view.take_action().is_none());
        lan_tx
            .send(LanReply::Peers(Err("HTTP 404: requestRejected".into())))
            .unwrap();
        view.update();
        assert_eq!(view.lan_status, "LAN unsupported");
        view.set_route(MachineRoute::Lan("node-a".into()));
        view.body = "keep".into();
        lan_tx
            .send(LanReply::History(
                "node-a".into(),
                6,
                Ok(serde_json::json!([{"parts":[{"text":"stale"}]}])),
            ))
            .unwrap();
        view.remote_history("node-a", None, 8, Ok(serde_json::json!([])));
        view.update();
        assert_eq!(view.body, "keep");
        lan_tx
            .send(LanReply::History("node-a".into(), 8, Err("denied".into())))
            .unwrap();
        view.update();
        assert!(view.body.contains("LAN history unavailable"));
        assert!(view.take_action().is_none());
        let (bounded, _blocked_worker) = mpsc::sync_channel(1);
        assert!(bounded.try_send(LanJob::Discover).is_ok());
        view.lan_work = bounded;
        view.lan_request("node-a".into(), LanKind::Usage, None, view.generation);
        assert!(view.machine_body.contains("LAN busy"));
        assert!(view.take_action().is_none());
        view.set_nodes(vec![("node-b".into(), "Remote B".into())]);
        view.query = "old project".into();
        view.scroll = 4;
        view.machine_scroll = 5;
        view.pick(1);
        assert_eq!(view.route, MachineRoute::Server("node-b".into()));
        assert!(view.query.is_empty());
        assert_eq!(view.scroll, 0);
        assert_eq!(view.machine_scroll, 0);
        assert!(
            matches!(view.take_action(),Some(LocalAction::Inventory(ref node,None,9)) if node=="node-b")
        );
        let (worker, requests) = mpsc::sync_channel(2);
        view.lan_work = worker;
        view.lan_peers = vec!["node-a".into()];
        view.picker = true;
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        view.handle(&Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: view.picker_rect.x + 1,
            row: view.picker_rect.y + 2,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(view.route, MachineRoute::Lan("node-a".into()));
        assert!(matches!(
            requests.try_recv(),
            Ok(LanJob::Read {
                kind: LanKind::Inventory,
                ..
            })
        ));
        assert!(view.take_action().is_none());
        view.picker = true;
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Char('2'),
            KeyModifiers::NONE,
        )));
        assert_eq!(view.route, MachineRoute::Server("node-b".into()));
        assert!(
            matches!(view.take_action(), Some(LocalAction::Inventory(ref node, None, _)) if node == "node-b")
        );
    }
    #[test]
    fn lan_peers_require_explicit_source_and_safe_identity() {
        let value = serde_json::json!({"source":"lan","peers":[{"nodeId":"ed25519:a"},{"nodeId":"ed25519:a"}]});
        assert_eq!(parse_lan_peers(value).unwrap(), ["ed25519:a"]);
        assert!(parse_lan_peers(serde_json::json!({"source":"server","peers":[]})).is_err());
        assert!(
            parse_lan_peers(serde_json::json!({"source":"lan","peers":[{"nodeId":"../bad"}]}))
                .is_err()
        );
    }
    #[test]
    fn single_line_labels_reject_newlines_tabs_and_bidi() {
        assert_eq!(single_line("a\nb\tc\u{202e}中"), "abc中");
    }
    #[test]
    fn earlier_history_merges_in_order_without_duplicate_turns() {
        let mut current = vec![serde_json::json!({"turnId":"2"}), serde_json::json!({"turnId":"3"})];
        let merged = prepend_history(vec![serde_json::json!({"turnId":"1"}), serde_json::json!({"turnId":"2"})], &mut current);
        assert_eq!(merged.iter().map(|v| v["turnId"].as_str().unwrap()).collect::<Vec<_>>(), ["1", "2", "3"]);
    }
    #[test]
    fn project_labels_use_basename_without_merging_paths() {
        assert_eq!(project_label("/Users/pai/project/"), "project");
        assert_eq!(project_label(r"C:\work\project\"), "project");
        assert_eq!(project_label("Other"), "Other");
        let rows = vec![
            SessionRow { id: "1".into(), title: "A".into(), project: "/a/shared".into(), provider: "codex".into(), updated_at: String::new() },
            SessionRow { id: "2".into(), title: "B".into(), project: "/b/shared".into(), provider: "codex".into(), updated_at: String::new() },
        ];
        let mut closed = std::collections::HashSet::new();
        closed.insert("/a/shared".to_string());
        let list = grouped_rows(rows.iter().collect(), &closed);
        assert!(matches!(&list[0], SessionItem::Project(path) if path == "/a/shared"));
        assert!(matches!(&list[1], SessionItem::Project(path) if path == "/b/shared"));
        assert!(matches!(&list[2], SessionItem::Row(row) if row.id == "2"));
    }
    #[test]
    fn grouped_projects_map_header_and_rows_when_collapsed() {
        let rows = vec![SessionRow { id: "1".into(), title: "First".into(), project: "项目 A".into(), provider: "codex".into(), updated_at: String::new() }, SessionRow { id: "2".into(), title: "Second".into(), project: "项目 B".into(), provider: "claude".into(), updated_at: String::new() }];
        let mut closed = std::collections::HashSet::new();
        let list = grouped_rows(rows.iter().collect(), &closed);
        assert!(matches!(&list[0], SessionItem::Project(name) if name == "项目 A"));
        assert!(matches!(&list[1], SessionItem::Row(row) if row.id == "1"));
        closed.insert("项目 A".into());
        let list = grouped_rows(rows.iter().collect(), &closed);
        assert!(matches!(&list[1], SessionItem::Project(name) if name == "项目 B"));
        assert!(matches!(&list[2], SessionItem::Row(row) if row.id == "2"));
        assert!(session_label(&rows[0], false, 24).contains("Codex"));
        assert_eq!(truncate_line("项目 ABCDEFG", 7), "项目 A…");
    }
    #[test]
    fn list_hits_start_at_first_row_and_respect_offsets_and_narrow_windows() {
        let area = Rect::new(5, 3, 10, 5);
        assert_eq!(list_hit(area, 20, Position::new(6, 3), 22), Some(20));
        assert_eq!(list_hit(area, 20, Position::new(6, 6), 22), None);
        assert_eq!(list_hit(area, 20, Position::new(5, 4), 22), None);
        assert_eq!(
            list_hit(Rect::new(0, 0, 1, 1), 0, Position::new(0, 0), 1),
            None
        );
    }
    #[test]
    fn search_is_flat_and_matches_project() {
        let rows = vec![
            SessionRow {
                id: "1".into(),
                title: "Fix".into(),
                project: "/work/alpha".into(),
                provider: "codex".into(),
                updated_at: "".into(),
            },
            SessionRow {
                id: "2".into(),
                title: "Docs".into(),
                project: "/work/beta".into(),
                provider: "claude".into(),
                updated_at: "".into(),
            },
        ];
        assert_eq!(
            visible_rows(&rows, "ALPHA", false)
                .iter()
                .map(|v| v.id.as_str())
                .collect::<Vec<_>>(),
            ["1"]
        );
    }
}

pub(crate) enum LocalAction {
    NeedCloud,
    OpenMachineSessions,
    Inventory(String, Option<String>, u64),
    History(String, String, Option<String>, u64),
    Progress(String, String, u64),
    Delivery(String, String, u64),
    Usage(String, bool, u64),
    Create(RemoteCreateAction),
    /// One message for a Server-routed Session; the console relays it.
    RemoteSend(String, String, String, u64),
}
/// State for embedding local views in the shared terminal event loop.
pub(crate) struct LocalView {
    work: mpsc::Sender<Command>,
    refresh_work: mpsc::Sender<Command>,
    replies: mpsc::Receiver<Reply>,
    inventory: Option<LocalInventory>,
    local_machine_id: Option<String>,
    local_machine_name: Option<String>,
    reopen_create: bool,
    selected: usize,
    collapsed_projects: std::collections::HashSet<String>,
    query: String,
    searching: bool,
    body: String,
    machine_body: String,
    machine_usage: Option<Vec<crate::tui_machine::UsageRow>>,
    usage_sequence: u64,
    usage_inflight: Option<(u64, u64)>,
    usage_epoch: u64,
    usage_visible: bool,
    usage_manual_pending: bool,
    usage_next_refresh: std::time::Instant,
    generation: u64,
    scroll: usize,
    list: ListState,
    rects: [Rect; 3],
    history_rect: Rect,
    opened_session: Option<String>,
    pinned_session: Option<SessionRow>,
    recent_limits: (usize, usize),
    opened_title: String,
    history_turns: Vec<serde_json::Value>,
    progress_todos: Vec<(String, String)>,
    progress_goal: Option<String>,
    queued_records: Vec<serde_json::Value>,
    queued_total: usize,
    queue_expanded: bool,
    transcript_state: crate::tui_conversation::TranscriptState,
    history_rendered: Option<std::sync::Arc<crate::tui_conversation::RenderedTranscript>>,
    history_cache_dirty: bool,
    history_prepare: crate::tui_history_prepare::HistoryPrepare,
    history_prepared_key: Option<crate::tui_history_prepare::PrepareKey>,
    history_requested_key: Option<crate::tui_history_prepare::PrepareKey>,
    history_snapshot: std::sync::Arc<[serde_json::Value]>,
    history_revision: u64,
    history_fold_revision: u64,
    history_anchor: Option<(Option<crate::tui_conversation::TranscriptAnchor>, usize)>,
    history_cursor: Option<String>,
    history_loading: bool,
    history_refreshing: bool,
    history_refresh_failed: bool,
    history_has_older_pages: bool,
    history_next_refresh: std::time::Instant,
    history_bottom: usize,
    session_stream: Option<crate::tui_session_stream::Stream>,
    stream_target: Option<crate::tui_session_stream::Target>,
    stream_denied: Option<(MachineRoute, String)>,
    stream_dirty: bool,
    stream_revision: u64,
    stream_auth: Option<crate::tui_session_stream::RemoteAuth>,
    stream_tenant: Option<String>,
    stream_retry_at: std::time::Instant,
    stream_retry_failures: u8,
    stream_retry_target: Option<(crate::tui_session_stream::Route, String)>,
    stream_needs_resync: bool,
    stream_turns: Vec<serde_json::Value>,
    stream_completed: std::collections::HashSet<String>,
    send_allowed: bool,
    delivery_mode: String,
    options: crate::tui_session_options::Options,
    dormant_consent: bool,
    diagnostic: String, diagnostic_open: bool,
    image_providers: Vec<String>, image_slots: Vec<(String, Rect, String)>,
    composer_focus: bool,
    composer_rect: Rect,
    draft_cursor: crate::tui_input::EditorCursor,
    draft: String,
    pending_send: bool,
    pending_status: String,
    forget_scope: Option<[String; 4]>,
    /// Identity of the persisted pending send: machine, session, request, transport.
    /// Kept while the outcome is unknown so a receipt is always checked against
    /// the original send, never against the Session being browsed.
    pending_scope: Option<[String; 4]>,
    /// Unsent text per Session, so browsing away and back never moves a draft
    /// into another Session.
    drafts: std::collections::HashMap<String, String>,
    forget_armed: bool,
    refresh_rect: Rect,
    machine_scroll: u16,
    pub(crate) machine: bool,
    machine_sessions: bool,
    view_switch_rect: Rect,
    machine_stats_rect: Rect,
    machine_details_rect: Rect,
    group_toggle_rect: Rect,
    machine_session_hits: Vec<(Rect, usize)>,
    machine_follow_selection: bool,
    machine_details: bool,
    nodes: Vec<(String, String)>,
    nodes_loaded: bool,
    all_nodes: Vec<(String, String)>,
    identity_scope: Option<(String, String)>,
    identity_epoch: u64,
    identity_match: Option<String>,
    identity_work: mpsc::SyncSender<IdentityJob>,
    identity_rx: mpsc::Receiver<IdentityReply>,
    local_identity_available: bool,
    identity_inflight: Option<u64>,
    identity_needs_check: bool,
    identity_checked_at: Option<std::time::Instant>,
    remote: Option<String>,
    route: MachineRoute,
    lan_peers: Vec<String>,
    lan_status: String,
    lan_busy: bool,
    lan_work: mpsc::SyncSender<LanJob>,
    lan_rx: mpsc::Receiver<LanReply>,
    picker: bool,
    picker_rect: Rect,
    picker_offset: usize,
    node_rect: Rect,
    machine_list_rect: Rect,
    machine_list: ListState,
    machine_cursor: usize,
    machine_focus: bool,
    picker_selected: usize,
    remote_cursor: Option<String>,
    remote_loading: bool,
    create: tui_session_create::SessionCreate,
    create_rect: Rect,
    created_session: Option<String>,
    load_more_rect: Rect,
    action: Option<LocalAction>,
}
impl LocalView {
    pub(crate) fn new() -> Self {
        let (lan_tx, lan_rx) = mpsc::channel();
        let (lan_work, lan_jobs) = mpsc::sync_channel(2);
        let lan_replies = lan_tx.clone();
        thread::spawn(move || {
            while let Ok(job) = lan_jobs.recv() {
                let node = LocalNode::installed();
                let reply = match job {
                    LanJob::Discover => LanReply::Peers(
                        node.and_then(|n| n.lan_discover())
                            .and_then(parse_lan_peers),
                    ),
                    LanJob::Read {
                        id,
                        kind,
                        session,
                        generation,
                    } => {
                        let result = match kind {
                            LanKind::Inventory => node.and_then(|n| n.lan_sessions(&id)),
                            LanKind::Usage => node.and_then(|n| n.lan_usage(&id)),
                            LanKind::History => node
                                .and_then(|n| n.lan_history(&id, session.as_deref().unwrap_or(""))),
                        };
                        match kind {
                            LanKind::Inventory => LanReply::Inventory(id, generation, result),
                            LanKind::Usage => LanReply::Usage(id, generation, result),
                            LanKind::History => LanReply::History(id, generation, result),
                        }
                    }
                };
                if lan_replies.send(reply).is_err() {
                    break;
                }
            }
        });
        let (identity_work, identity_jobs) = mpsc::sync_channel::<IdentityJob>(1);
        let (identity_tx, identity_rx) = mpsc::channel::<IdentityReply>();
        thread::spawn(move || {
            while let Ok(job) = identity_jobs.recv() {
                let mut matched = None;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
                if let Ok(node) = LocalNode::installed() {
                    for id in job.nodes.iter().take(128) {
                        if std::time::Instant::now() >= deadline { break; }
                        if node.resolve_server_node(&job.origin, &job.tenant, id).ok().as_deref() == Some(job.host.as_str()) { matched = Some(id.clone()); break; }
                    }
                }
                if identity_tx.send(IdentityReply { epoch: job.epoch, matched }).is_err() { break; }
            }
        });
        let (work, commands) = mpsc::channel::<Command>();
        let (sender, replies) = mpsc::channel::<Reply>();
        let (refresh_work, refresh_commands) = mpsc::channel::<Command>();
        let refresh_replies = sender.clone();
        // Periodic reads must not hold up the worker handling a human send or receipt.
        thread::spawn(move || {
            let node = LocalNode::installed();
            while let Ok(command) = refresh_commands.recv() {
                let reply = match command {
                    Command::History(g,id,cursor)=>{let page=node.as_ref().map_err(Clone::clone).and_then(|n|n.history_page(&id,cursor.as_deref()));Some(Reply::History(g,cursor,page))},
                    Command::Queued(g,machine,session)=>{let rows=node.as_ref().map_err(Clone::clone).and_then(|n|n.queued(&machine,&session));Some(Reply::Queued(g,rows))}, _=>None,
                };
                if let Some(reply)=reply {if refresh_replies.send(reply).is_err(){break;}}
            }
        });
        thread::spawn(move || {
            let node = LocalNode::installed();
            while let Ok(command) = commands.recv() {
                let result = node.as_ref().map_err(Clone::clone);
                match command {
                    Command::Inventory(g) => {
                        let _ =
                            sender.send(Reply::Inventory(g, result.and_then(|n| n.inventory())));
                    }
                    Command::History(g, id, cursor) => {
                        let page = result.and_then(|n| n.history_page(&id, cursor.as_deref()));
                        let _ = sender.send(Reply::History(g, cursor, page));
                    }
                    Command::Send(g, machine, id, text, transport) => { let response = result.map_err(|e| (false, e)).and_then(|n| n.send_once(&machine, &id, &text, &transport)); let _ = sender.send(Reply::Send(g, response)); }
                    Command::Config(g, id) => { let response = result.and_then(|n| n.session_config(&id)); let _ = sender.send(Reply::Config(g,id,response)); }
                    Command::PatchConfig(g, id, patch) => { let response = result.and_then(|n| n.patch_session_config(&id,patch)); let _ = sender.send(Reply::Config(g,id,response)); }
                    Command::DeliveryOptions(g, id) => { let response = result.and_then(|n| n.delivery_options(&id)); let _ = sender.send(Reply::DeliveryOptions(g, id, response)); }
                    Command::Progress(g, id) => { let response = result.and_then(|n| n.progress(&id)); let _ = sender.send(Reply::Progress(g, id, response)); }
                    Command::Receipt(g, machine) => { let response = result.and_then(|n| n.pending_receipt(&machine)); let _ = sender.send(Reply::Receipt(g, response)); }
                    Command::Pending(g) => { let response = result.and_then(|n| n.pending()); let _ = sender.send(Reply::Pending(g, response)); }
                    Command::Queued(g,machine,session) => { let response=result.and_then(|n|n.queued(&machine,&session));let _=sender.send(Reply::Queued(g,response)); }
                    Command::QueueCheck(g,machine,session,id) => { let response=result.and_then(|n|n.queue_receipt(&machine,&session,&id));let _=sender.send(Reply::QueueCheck(g,response)); }
                    Command::Forget(g, scope) => { let response = result.and_then(|n| n.forget_pending(&scope)); let _ = sender.send(Reply::Forget(g, response)); }
                    Command::Usage(g, refresh) => {
                        let _ = sender.send(Reply::Usage(
                            g,
                            result.and_then(|n| Ok((n.local_host()?, n.machine_usage(refresh)?))),
                        ));
                    }
                }
            }
        });
        let _ = work.send(Command::Inventory(0));
        Self {
            work,
            refresh_work,
            replies,
            inventory: None,
            local_machine_id: None,
            local_machine_name: None,
            reopen_create: false,
            selected: 0,
            collapsed_projects: std::collections::HashSet::new(),
            query: String::new(),
            searching: false,
            body: "Loading local Node…".into(),
            machine_body: "Loading local Machine…".into(),
            machine_usage: None,
            usage_sequence: 0, usage_inflight: None, usage_epoch: 0, usage_visible: false, usage_manual_pending: false, usage_next_refresh: std::time::Instant::now(),
            generation: 0,
            scroll: 0,
            list: ListState::default(),
            rects: [Rect::default(); 3],
            history_rect: Rect::default(),
            opened_session: None, pinned_session: None, recent_limits: (4, 4),
            opened_title: String::new(),
            history_turns: Vec::new(),
            progress_todos: Vec::new(),
            progress_goal: None,
            queued_records: Vec::new(),
            queued_total: 0,
            queue_expanded: false,
            transcript_state: crate::tui_conversation::TranscriptState::default(),
            history_rendered: None, history_cache_dirty: true,
            history_prepare: crate::tui_history_prepare::HistoryPrepare::new(), history_prepared_key: None, history_requested_key: None, history_snapshot: std::sync::Arc::from([]), history_revision: 0, history_fold_revision: 0, history_anchor: None,
            history_cursor: None,
            history_loading: false,
            history_refreshing: false,
            history_refresh_failed: false,
            history_has_older_pages: false,
            history_next_refresh: std::time::Instant::now() + std::time::Duration::from_secs(5),
            history_bottom: 0,
            session_stream: None, stream_target: None, stream_denied: None, stream_dirty: false, stream_revision: 0, stream_auth: None, stream_tenant: None, stream_retry_at: std::time::Instant::now(), stream_retry_failures: 0, stream_retry_target: None, stream_needs_resync: false, stream_turns: Vec::new(), stream_completed: Default::default(),
            send_allowed: false,
            delivery_mode: "readOnly".into(),
            options: Default::default(), dormant_consent: false, diagnostic: String::new(), diagnostic_open: false, image_providers: Vec::new(), image_slots: Vec::new(),
            composer_focus: false,
            composer_rect: Rect::default(),
            draft_cursor: Default::default(),
            draft: String::new(),
            pending_send: false,
            pending_status: String::new(),
            forget_scope: None,
            pending_scope: None,
            drafts: Default::default(),
            forget_armed: false,
            refresh_rect: Rect::default(),
            machine_scroll: 0,
            machine: false,
            machine_sessions: false,
            view_switch_rect: Rect::default(),
            machine_stats_rect: Rect::default(),
            machine_details_rect: Rect::default(),
            group_toggle_rect: Rect::default(),
            machine_session_hits: Vec::new(),
            machine_follow_selection: false,
            machine_details: false,
            nodes: Vec::new(),
            nodes_loaded: false,
            all_nodes: Vec::new(), identity_scope: None, identity_epoch: 0, identity_match: None,
            identity_work, identity_rx, local_identity_available: false, identity_inflight: None, identity_needs_check: false, identity_checked_at: None,
            remote: None,
            route: MachineRoute::Local,
            lan_peers: Vec::new(),
            lan_status: "LAN not checked".into(),
            lan_busy: false,
            lan_work,
            lan_rx,
            picker: false,
            picker_rect: Rect::default(),
            picker_offset: 0,
            node_rect: Rect::default(),
            machine_list_rect: Rect::default(),
            machine_list: ListState::default(),
            machine_cursor: 0,
            machine_focus: true,
            picker_selected: 0,
            remote_cursor: None,
            remote_loading: false,
            create: tui_session_create::SessionCreate::new(),
            create_rect: Rect::default(),
            created_session: None,
            load_more_rect: Rect::default(),
            action: None,
        }
    }
    pub(crate) fn take_action(&mut self) -> Option<LocalAction> {
        self.action
            .take()
            .or_else(|| self.create.take_remote().map(LocalAction::Create))
    }
    pub(crate) fn create_reply(
        &mut self,
        action: RemoteCreateAction,
        result: Result<serde_json::Value, String>,
    ) {
        self.create.remote_reply(action, result);
    }
    #[cfg(test)]
    pub(crate) fn set_nodes(&mut self, nodes: Vec<(String, String)>) {
        self.set_nodes_scoped(nodes, String::new(), None);
    }
    pub(crate) fn set_nodes_scoped(&mut self, nodes: Vec<(String, String)>, origin: String, tenant: Option<String>) {
        self.nodes_loaded = true;
        self.all_nodes = nodes;
        self.identity_epoch = self.identity_epoch.wrapping_add(1);
        self.identity_match = None;
        self.identity_needs_check = true;
        self.identity_checked_at = None;
        let identity_scope = tenant.filter(|t| !t.is_empty()).filter(|_| !origin.is_empty()).map(|t| (origin, t));
        if self.identity_scope != identity_scope { self.history_turns.clear(); self.clear_history_layout(); }
        self.identity_scope = identity_scope;
        self.nodes = self.all_nodes.clone();
        self.queue_identity_check();
    }
    fn queue_identity_check(&mut self) {
        if !self.local_identity_available || !self.identity_needs_check || self.identity_inflight.is_some() { return; }
        if let (Some((origin,tenant)), Some(host)) = (&self.identity_scope, &self.local_machine_id) {
            let job = IdentityJob { epoch:self.identity_epoch, origin:origin.clone(), tenant:tenant.clone(), host:host.clone(), nodes:self.all_nodes.iter().map(|n|n.0.clone()).collect() };
            if self.identity_work.try_send(job).is_ok() {
                self.identity_inflight = Some(self.identity_epoch);
                self.identity_needs_check = false;
            }
        }
    }
    fn apply_identity_filter(&mut self) {
        let hidden = self.identity_match.as_deref().filter(|id| self.local_identity_available && !(matches!(&self.route, MachineRoute::Server(selected) if selected == id) && (!self.draft.is_empty() || self.pending_send)));
        let selected_hidden = hidden.is_some_and(|id| matches!(&self.route, MachineRoute::Server(selected) if selected == id));
        self.nodes = self.all_nodes.iter().filter(|(id,_)| Some(id.as_str()) != hidden).cloned().collect();
        if selected_hidden { self.pick(0); }
    }
    /// Drafts belong to one machine and one Session: the same native Session id
    /// can exist on two machines (a copied Session), and text typed against one
    /// must never appear, or be sent, on the other.
    fn draft_key(machine: &str, session: &str) -> String {
        format!("{machine}\u{0}{session}")
    }
    /// The machine identity of the route currently being browsed.
    fn route_machine_key(&self) -> String {
        match &self.route {
            MachineRoute::Local => format!("local:{}", self.local_machine_id.as_deref().unwrap_or("")),
            MachineRoute::Lan(id) => format!("lan:{id}"),
            MachineRoute::Server(id) => format!("server:{id}"),
        }
    }
    /// Keep the current Session's unsent text before the view moves elsewhere.
    fn stash_draft(&mut self) {
        if let Some(session) = self.opened_session.clone()
            && !self.draft.is_empty()
        {
            let machine = self.route_machine_key();
            let text = std::mem::take(&mut self.draft);
            self.draft_cursor = Default::default();
            self.drafts.insert(Self::draft_key(&machine, &session), text);
        }
    }
    /// Put back the text that belongs to the Session being opened on this
    /// machine. A Session with no saved text starts empty; text never follows
    /// the reader to another machine or another Session.
    fn restore_draft(&mut self, session: &str) {
        let machine = self.route_machine_key();
        let key = Self::draft_key(&machine, session);
        self.draft = self.drafts.remove(&key).unwrap_or_default(); self.draft_cursor = Default::default();
    }
    /// Drop the parked draft for this pending send only when it is the same
    /// text that was sent. A different unsent text, or the same Session id on
    /// another machine, is left alone.
    fn forget_parked_draft(&mut self, pending: &serde_json::Value) {
        let (Some(machine), Some(session), Some(text)) = (
            pending["machineId"].as_str(),
            pending["sessionId"].as_str(),
            pending["text"].as_str(),
        ) else {
            return;
        };
        let key = Self::draft_key(&format!("local:{machine}"), session);
        if self.drafts.get(&key).is_some_and(|parked| parked.as_str() == text) {
            self.drafts.remove(&key);
        }
    }
    /// True when the receipt's pending send belongs to the Session on screen,
    /// on this same local machine. Comparing the Session id alone would match a
    /// same-named Session from another machine.
    fn receipt_matches_view(&self, pending: &serde_json::Value) -> bool {
        let machine = pending["machineId"].as_str().unwrap_or("");
        !machine.is_empty()
            && self.route == MachineRoute::Local
            && self.local_machine_id.as_deref() == Some(machine)
            && self.opened_session.as_deref() == pending["sessionId"].as_str()
    }
    fn learn_pending_scope(&mut self, record: &serde_json::Value) {
        let (Some(machine), Some(session), Some(request)) = (
            record["machineId"].as_str(),
            record["sessionId"].as_str(),
            record["requestId"].as_str(),
        ) else {
            return;
        };
        let scope = [
            machine.to_owned(),
            session.to_owned(),
            request.to_owned(),
            record.get("transport").and_then(serde_json::Value::as_str).unwrap_or("live").to_owned(),
        ];
        self.pending_scope = Some(scope.clone());
        self.forget_scope = Some(scope);
    }
    fn clear_pending_scope(&mut self) {
        self.pending_scope = None;
        self.forget_scope = None;
    }
    fn set_route(&mut self, route: MachineRoute) {
        self.remote = match &route {
            MachineRoute::Server(id) => Some(id.clone()),
            _ => None,
        };
        if self.route != route { self.history_turns.clear(); self.clear_history_layout(); }
        self.route = route;
    }
    fn discover_lan(&mut self) {
        if self.lan_busy {
            return;
        }
        match self.lan_work.try_send(LanJob::Discover) {
            Ok(()) => {
                self.lan_busy = true;
                self.lan_status = "LAN scanning…".into();
            }
            Err(_) => self.lan_status = "LAN busy · retry".into(),
        }
    }
    fn lan_request(&mut self, id: String, kind: LanKind, session: Option<String>, generation: u64) {
        if self
            .lan_work
            .try_send(LanJob::Read {
                id,
                kind,
                session,
                generation,
            })
            .is_err()
        {
            match kind {
                LanKind::Usage => { self.machine_usage = None; self.machine_body = "LAN busy · retry".into(); },
                _ => self.body = "LAN busy · retry".into(),
            }
        }
    }
    pub(crate) fn help_shortcut_allowed(&self) -> bool {
        !self.picker && !self.searching && !self.create.visible && !self.composer_focus
    }
    pub(crate) fn open_picker(&mut self) {
        self.picker = true;
        self.picker_offset = 0;
        self.picker_selected = 0;
        self.discover_lan();
    }
    pub(crate) fn remote_inventory(
        &mut self,
        node: &str,
        g: u64,
        result: Result<serde_json::Value, String>,
        append: bool,
    ) {
        if self.route != MachineRoute::Server(node.into())
            || self.remote.as_deref() != Some(node)
            || self.generation != g
        {
            return;
        }
        self.remote_loading = false;
        match result {
            Ok(v) => match crate::tui_local_node::parse_rows(&v) {
                Ok(rows) => {
                    if append {
                        if let Some(inv) = &mut self.inventory {
                            inv.rows.extend(rows);
                        }
                    } else {
                        self.inventory = Some(LocalInventory {
                            machine_id: node.into(),
                            machine_name: self
                                .nodes
                                .iter()
                                .find(|(id, _)| id == node)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_else(|| node.into()),
                            rows,
                            stale: v["inventoryStale"] == true,
                        });
                        self.selected = 0;
                        self.sync_opened_selection();
                    }
                    self.remote_cursor = v["nextCursor"].as_str().map(str::to_owned);
                    let mut status = vec!["Select a Session"];
                    if self.remote_cursor.is_some() {
                        status.push("More Sessions available · press m");
                    }
                    if v["sourceComplete"] != true {
                        status.push("Source completeness unknown or incomplete");
                    }
                    if v["inventoryStale"] == true {
                        status.push("Inventory is stale");
                    }
                    if v["transportStale"] == true {
                        status.push("Transport is stale");
                    }
                    self.body = status.join("\n");
                    if let Some(id) = self.created_session.take() {
                        self.query.clear();
                        if let Some(row) = self.inventory.as_ref().and_then(|v| v.rows.iter().find(|row| row.id == id)) {
                            let project = if row.project.trim().is_empty() { "Other".to_string() } else { single_line(&row.project) };
                            self.collapsed_projects.remove(&project);
                        }
                        if let Some(index) = self
                            .inventory
                            .as_ref()
                            .and_then(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).iter().position(|item| matches!(item, SessionItem::Row(row) if row.id == id)))
                        {
                            self.selected = index;
                            self.open_selected();
                        } else {
                            self.body = "Created Session not yet in inventory · refresh".into();
                        }
                    }
                }
                Err(e) => self.body = self.error_info(&e),
            },
            Err(e) => self.body = format!("Remote inventory unavailable: {}", self.error_info(&e)),
        }
    }
    pub(crate) fn remote_delivery(&mut self, node: &str, g: u64, result: Result<serde_json::Value, String>) {
        if self.route != MachineRoute::Server(node.to_owned()) || self.generation != g {
            return;
        }
        let Ok(value) = result else { return };
        match value.get("mode").and_then(serde_json::Value::as_str) {
            Some("live") => { self.send_allowed = true; self.delivery_mode = "live".into(); }
            Some("dormant") => { self.send_allowed = true; self.delivery_mode = "dormant".into(); }
            Some("nativeQueue") => { self.send_allowed = true; self.delivery_mode = "nativeQueue".into(); }
            _ => { self.send_allowed = false; self.delivery_mode = "readOnly".into(); }
        }
    }

    pub(crate) fn remote_progress(&mut self, node: &str, g: u64, result: Result<serde_json::Value, String>) {
        if self.route == MachineRoute::Server(node.to_owned()) && self.generation == g {
            self.apply_progress(result.ok());
        }
    }

    /// The Node reports the agent's own goal/todos; they are display-only.
    fn apply_progress(&mut self, value: Option<serde_json::Value>) {
        let Some(value) = value else { return };
        self.progress_goal = value.get("goal").and_then(|goal| goal.get("objective")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
        self.progress_todos = value.get("todos").and_then(|v| v.as_array()).map(|rows| rows.iter().filter_map(|row| {
            let text = row.get("text").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
            let status = row.get("status").and_then(|v| v.as_str()).unwrap_or("pending");
            Some((text.to_owned(), status.to_owned()))
        }).collect()).unwrap_or_default();
        self.stream_dirty = true;
    }

    pub(crate) fn remote_history(
        &mut self,
        node: &str,
        cursor: Option<String>,
        g: u64,
        result: Result<serde_json::Value, String>,
    ) {
        if self.route == MachineRoute::Server(node.into())
            && self.remote.as_deref() == Some(node)
            && self.generation == g
        {
            self.history_loading = false;
            match result {
                Ok(v) => {
                    let parsed: Result<pharos_api::SessionHistoryPage, _> = serde_json::from_value(v);
                    match parsed {
                        Ok(page) => {
                            let mut turns = serde_json::to_value(page.turns).ok()
                                .and_then(|v| v.as_array().cloned()).unwrap_or_default();
                            if cursor.is_some() {
                                turns = prepend_history(turns, &mut self.history_turns);
                                self.history_has_older_pages = true;
                            }
                            let changed = self.history_turns != turns;
                            self.history_turns = turns;
                            self.history_cache_dirty |= changed;
                            self.history_cursor = page.next_cursor;
                            self.history_has_older_pages = self.history_cursor.is_some();
                            self.send_allowed = true;
                            self.delivery_mode = "server".into();
                            self.action = Some(LocalAction::Delivery(node.to_owned(), self.opened_session.clone().unwrap_or_default(), g));
                            self.body.clear();
                        }
                        Err(_) => self.body = "Invalid Session history".into(),
                    }
                }
                Err(e) => self.body = format!("History unavailable: {}", self.error_info(&e)),
            }
            self.scroll = 0;
            self.stream_dirty = true;
        }
    }
    /// A Server-routed send finished. Refresh the transcript on success; on a
    /// failure keep the draft so the user can decide what to do, never resend.
    pub(crate) fn remote_sent(
        &mut self,
        node: &str,
        session: &str,
        g: u64,
        result: Result<serde_json::Value, String>,
    ) {
        if self.generation != g || self.opened_session.as_deref() != Some(session) {
            return;
        }
        self.pending_send = false;
        match result {
            Ok(_) => {
                self.pending_status.clear();
                self.draft.clear();
                self.draft_cursor = Default::default();
                self.action = Some(LocalAction::History(node.into(), session.into(), None, g));
            }
            Err(error) => {
                self.pending_status = format!("Send failed · {}", self.error_info(&error));
            }
        }
        self.stream_dirty = true;
    }
    pub(crate) fn remote_usage(
        &mut self,
        node: &str,
        g: u64,
        result: Result<serde_json::Value, String>,
    ) {
        if self.route == MachineRoute::Server(node.into())
            && self.remote.as_deref() == Some(node)
            && self.generation == g
        {
            self.set_usage(result.and_then(|v| crate::tui_machine::usage_rows(node, &v)), "Usage unavailable");
        }
    }
    fn set_usage(&mut self, result: Result<Vec<crate::tui_machine::UsageRow>, String>, failure: &str) {
        match result {
            Ok(rows) => { self.machine_usage = Some(rows); self.machine_body.clear(); }
            Err(error) => { self.machine_usage = None; self.machine_body = format!("{failure}: {}", self.error_info(&error)); }
        }
    }
    fn open_create(&mut self) {
        if !self.draft.is_empty() || self.pending_send { self.pending_status = "Finish or inspect Session draft first".into(); return; }
        let local = self.route == MachineRoute::Local;
        let host = if local {
            self.local_machine_id
                .clone()
                .or_else(|| self.inventory.as_ref().map(|v| v.machine_id.clone()))
        } else {
            None
        };
        let label = match &self.route {
            MachineRoute::Local => "Local".into(),
            MachineRoute::Lan(id) => format!("⇄ {}", single_line(id)),
            MachineRoute::Server(id) => format!("Server {}", single_line(id)),
        };
        let remote = match &self.route {
            MachineRoute::Server(id) => Some(id.clone()),
            _ => None,
        };
        self.create.open(host, label, local, remote);
    }
    fn pick(&mut self, index: usize) {
        // An unresolved send must not trap the reader: browsing other Machines
        // stays read-only, and the draft is parked with its own Session.
        if !self.draft.is_empty() && !self.pending_send { self.pending_status = "Finish or inspect Session draft first".into(); return; }
        self.invalidate_local_usage();
        self.picker_offset = 0;
        let server_start = 1 + self.lan_peers.len();
        if index >= server_start + self.nodes.len() {
            if !self.nodes_loaded && index == server_start + self.nodes.len() {
                self.picker = false;
                self.action = Some(LocalAction::NeedCloud);
            }
            return;
        }
        self.picker = false;
        self.create.invalidate();
        self.stash_draft();
        self.opened_session = None;
        self.draft.clear(); self.draft_cursor = Default::default();
        self.options.reset(); self.dormant_consent = false;
        self.pinned_session = None;
        self.opened_title.clear();
        self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = true;
        self.queued_records.clear(); self.queued_total=0; self.queue_expanded=false;
        self.history_refreshing = false; self.history_refresh_failed = false; self.history_has_older_pages = false;
        self.transcript_state = Default::default();
        self.history_cursor = None;
        self.send_allowed = false;
        self.delivery_mode = "readOnly".into();
        self.composer_focus = false;
        self.generation += 1;
        self.remote_cursor = None;
        self.remote_loading = false;
        self.query.clear();
        self.searching = false;
        self.selected = 0;
        self.scroll = 0;
        self.machine_scroll = 0;
        self.inventory = None;
        self.body = "Loading Sessions…".into();
        self.machine_usage = None;
        self.machine_body = "Loading Machine…".into();
        if index == 0 {
            self.set_route(MachineRoute::Local);
            let _ = self.work.send(Command::Inventory(self.generation));
            if self.machine {
                self.request_local_usage(false);
            }
        } else if index < server_start {
            let id = self.lan_peers[index - 1].clone();
            self.set_route(MachineRoute::Lan(id.clone()));
            self.lan_request(
                id,
                if self.machine && !self.machine_sessions {
                    LanKind::Usage
                } else {
                    LanKind::Inventory
                },
                None,
                self.generation,
            );
        } else if let Some((id, _)) = self.nodes.get(index - server_start) {
            let id = id.clone();
            self.set_route(MachineRoute::Server(id.clone()));
            self.remote_loading = !self.machine || self.machine_sessions;
            self.action = Some(if self.machine && !self.machine_sessions {
                LocalAction::Usage(id, false, self.generation)
            } else {
                LocalAction::Inventory(id, None, self.generation)
            });
        }
        if std::mem::take(&mut self.reopen_create) {
            self.open_create();
        }
    }
    pub(crate) fn select_machine(&mut self) {
        self.invalidate_local_usage();
        self.machine_sessions = false;
        self.machine = true;
        // Presentation changes retain the selected Session request generation.
        self.machine_usage = None;
        self.machine_body = "Loading Machine…".into();
        self.machine_scroll = 0;
        if let MachineRoute::Lan(id) = &self.route {
            self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
        } else if let Some(id) = &self.remote {
            self.action = Some(LocalAction::Usage(id.clone(), false, self.generation));
        } else {
            self.request_local_usage(false);
        }
    }
    pub(crate) fn select_sessions(&mut self) {
        self.invalidate_local_usage();
        self.query.clear();
        self.searching = false;
        self.machine_sessions = false;
        self.load_sessions();
    }
    pub(crate) fn open_machine_sessions(&mut self) {
        self.invalidate_local_usage();
        self.machine_sessions = true;
        self.load_sessions();
        self.machine = true;
        self.machine_focus = false;
        self.machine_scroll = 0;
    }
    fn load_sessions(&mut self) {
        self.machine = false;
        self.selected = 0;
        if let MachineRoute::Lan(id) = &self.route {
            self.generation += 1;
            self.body = "Loading Sessions…".into();
            self.lan_request(id.clone(), LanKind::Inventory, None, self.generation);
        } else if let Some(id) = &self.remote {
            self.generation += 1;
            self.remote_loading = true;
            self.action = Some(LocalAction::Inventory(id.clone(), None, self.generation));
        } else if self.inventory.is_none() {
            let _ = self.work.send(Command::Inventory(self.generation));
        } else if self.body == "Loading history…" {
            self.body = "Select a Session".into();
        }
    }
    fn sync_opened_selection(&mut self) {
        if self.machine { return; }
        if let (Some(inventory), Some(pinned)) = (&self.inventory, &self.pinned_session) {
            let project = if pinned.project.trim().is_empty() { "Other".to_owned() } else { single_line(&pinned.project) };
            self.collapsed_projects.remove(&project);
            self.selected = session_groups_limited(&inventory.rows, &self.query, &self.collapsed_projects, false, Some(pinned), self.recent_limits).iter().position(|item| matches!(item, SessionItem::Row(row) if row.id == pinned.id)).unwrap_or(usize::MAX);
        }
    }
    fn toggle_all_projects(&mut self) {
        let Some(inventory) = &self.inventory else { return };
        let projects: std::collections::HashSet<String> = inventory.rows.iter().map(|row| if row.project.trim().is_empty() { "Other".to_owned() } else { single_line(&row.project) }).collect();
        if projects.is_empty() { return; }
        if projects.iter().all(|p| self.collapsed_projects.contains(p)) { self.collapsed_projects.clear(); }
        else { self.collapsed_projects.extend(projects); }
        self.selected = 0;
        self.machine_scroll = 0;
        self.machine_follow_selection = true;
    }
    fn load_older(&mut self) {
        if self.history_loading {
            return;
        }
        let (Some(id), Some(cursor)) = (self.opened_session.clone(), self.history_cursor.clone()) else {
            return;
        };
        match self.route.clone() {
            MachineRoute::Local => {
                self.history_loading = true;
                let _ = self.work.send(Command::History(self.generation, id, Some(cursor)));
            }
            MachineRoute::Server(node) => {
                self.history_loading = true;
                self.action = Some(LocalAction::History(node, id, Some(cursor), self.generation));
            }
            MachineRoute::Lan(_) => {}
        }
    }
    fn open_selected(&mut self) {
        // While a send outcome is unknown, opening another Session is a
        // read-only action; the draft stays with the Session that owns it.
        if !self.draft.is_empty() && !self.pending_send { self.pending_status = "Finish or inspect Session draft first".into(); return; }
        let project = self.inventory.as_ref().and_then(|v| match session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).get(self.selected) { Some(SessionItem::Project(name)) => Some(name.clone()), _ => None });
        if let Some(name) = project {
            if !self.collapsed_projects.remove(&name) { self.collapsed_projects.insert(name); }
            return;
        }
        if let Some(row) = self
            .inventory
            .as_ref()
            .and_then(|v| match session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).get(self.selected) { Some(SessionItem::Row(row)) => Some((*row).clone()), _ => None })
        {
            self.generation += 1;
            self.remote_loading = false;
            let pinned = row.clone();
            let opened_id = pinned.id.clone();
            self.opened_title = single_line(&row.title);
            self.stash_draft();
            self.opened_session = Some(opened_id.clone());
            self.restore_draft(&opened_id);
            self.pinned_session = Some(pinned);
            if self.machine_sessions { self.machine = false; }
            self.sync_opened_selection();
            self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = true;
            self.queued_records.clear(); self.queued_total=0; self.queue_expanded=false;
            self.history_refreshing = false; self.history_refresh_failed = false; self.history_has_older_pages = false;
            self.history_next_refresh = std::time::Instant::now() + std::time::Duration::from_secs(5);
            self.transcript_state = Default::default();
            self.scroll = 0;
            self.history_cursor = None;
            self.send_allowed = false;
            self.delivery_mode = "readOnly".into(); self.options.reset(); self.dormant_consent = false;
            self.history_loading = true;
            self.body = "Loading history…".into();
            if let MachineRoute::Lan(id) = &self.route {
                self.lan_request(
                    id.clone(),
                    LanKind::History,
                    Some(row.id.clone()),
                    self.generation,
                );
            } else if let Some(id) = &self.remote {
                self.action = Some(LocalAction::History(
                    id.clone(),
                    row.id.clone(),
                    None,
                    self.generation,
                ));
            } else {
                let _ = self
                    .work
                    .send(Command::History(self.generation, row.id.clone(), None));
                self.pending_send = true;
                let _ = self.work.send(Command::Pending(self.generation));
                if let Some(machine)=self.local_machine_id.clone() { let _=self.refresh_work.send(Command::Queued(self.generation,machine,row.id.clone())); }
                let _ = self.work.send(Command::DeliveryOptions(self.generation, row.id.clone()));
                let _ = self.work.send(Command::Config(self.generation, row.id.clone()));
                let _ = self.work.send(Command::Progress(self.generation, row.id.clone()));
            }
        }
    }
    fn request_local_usage(&mut self, refresh: bool) {
        if self.usage_inflight.is_some() {
            self.usage_manual_pending |= refresh;
            return;
        }
        self.usage_sequence = self.usage_sequence.wrapping_add(1);
        let sequence = self.usage_sequence;
        if self.work.send(Command::Usage(sequence, refresh)).is_ok() {
            self.usage_inflight = Some((sequence, self.usage_epoch));
            self.usage_next_refresh = std::time::Instant::now() + std::time::Duration::from_secs(15);
        }
    }
    fn invalidate_local_usage(&mut self) {
        self.usage_epoch = self.usage_epoch.wrapping_add(1);
        self.usage_manual_pending = false;
        self.usage_next_refresh = std::time::Instant::now();
    }
    pub(crate) fn refresh_machine_if_due(&mut self, visible: bool) {
        if self.usage_visible && !visible { self.invalidate_local_usage(); }
        self.usage_visible = visible;
        self.refresh_machine_at(visible, std::time::Instant::now());
    }
    fn refresh_machine_at(&mut self, visible: bool, now: std::time::Instant) {
        if visible && self.machine && !self.machine_sessions && !self.picker && !self.create.visible && !self.options.open && !self.diagnostic_open
            && self.route == MachineRoute::Local && self.usage_inflight.is_none()
            && now >= self.usage_next_refresh {
            self.request_local_usage(false);
            self.usage_next_refresh = now + std::time::Duration::from_secs(15);
        }
    }
    pub(crate) fn set_session_stream_auth(&mut self, auth: crate::tui_session_stream::RemoteAuth, tenant: Option<String>) {
        if self.stream_tenant != tenant { self.session_stream = None; self.stream_turns.clear(); self.stream_completed.clear(); self.history_turns.clear(); self.clear_history_layout(); }
        self.stream_auth = Some(auth); self.stream_tenant = tenant;
    }
    fn overlay_stream_turns(&mut self) {
        if self.scroll > 0 { self.capture_history_anchor(); }
        for turn in &self.stream_turns {
            if let Some(id) = turn["turnId"].as_str() {
                let unchanged = self.history_turns.iter().find(|row| row["turnId"].as_str() == Some(id)).is_some_and(|existing| existing == turn);
                if unchanged { continue; }
                self.stream_revision = self.stream_revision.saturating_add(1);
                self.history_cache_dirty = true;
                if let Some(existing) = self.history_turns.iter_mut().find(|row| row["turnId"].as_str() == Some(id)) { *existing = turn.clone(); }
                else { self.history_turns.push(turn.clone()); }
            }
        }
    }
    fn deny_session_stream(&mut self) {
        if let Some(session) = self.opened_session.clone() { self.stream_denied = Some((self.route.clone(), session)); }
        self.generation = self.generation.wrapping_add(1);
        self.stash_draft();
        self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = false;
        self.stream_turns.clear(); self.stream_completed.clear(); self.stream_dirty = false; self.stream_needs_resync = false;
        self.history_cursor = None; self.history_loading = false; self.history_refreshing = false;
        self.queued_records.clear(); self.queued_total = 0; self.queue_expanded = false;
        self.opened_title.clear(); self.options.reset(); self.send_allowed = false; self.delivery_mode = "readOnly".into();
        self.pending_status.clear(); self.diagnostic.clear(); self.diagnostic_open = false;
        self.body = "Session access denied".into(); self.session_stream = None;
    }
    pub(crate) fn refresh_session_stream(&mut self, visible: bool) {
        use crate::tui_session_stream::{Route, Stream, Target, Update};
        let blocked = self.opened_session.as_ref().is_some_and(|session| self.stream_denied.as_ref().is_some_and(|(route, denied)| route == &self.route && denied == session));
        let target = if visible && !blocked && !self.machine && !self.picker && !self.create.visible && !self.options.open && !self.diagnostic_open {
            self.opened_session.clone().and_then(|session| {
                let route = match &self.route { MachineRoute::Local => Route::Local, MachineRoute::Server(node) => Route::Remote { node: node.clone(), tenant: self.stream_tenant.clone()? }, MachineRoute::Lan(_) => return None };
                Some(Target { generation: self.generation, session, route })
            })
        } else { None };
        if self.stream_target != target {
            self.session_stream = None; self.stream_turns.clear(); self.stream_completed.clear(); self.stream_needs_resync = false; self.stream_dirty = false; self.stream_target = target.clone();
        }
        if let Some(target) = target {
            let identity = (target.route.clone(), target.session.clone());
            if self.stream_retry_target.as_ref() != Some(&identity) {
                self.stream_retry_target = Some(identity);
                self.stream_retry_failures = 0;
                self.stream_retry_at = std::time::Instant::now();
            }
            if self.session_stream.is_none() && self.stream_retry_failures < 4 && std::time::Instant::now() >= self.stream_retry_at {
                let token = if matches!(target.route, Route::Local) { LocalNode::installed().ok().map(|n| n.stream_token_file()) } else { Some(Default::default()) };
                if let Some(token) = token { self.session_stream = Stream::start(target, self.stream_auth.clone(), token); }
                if self.session_stream.is_none() { self.session_stream_failed(); }
            }
        }
        let mut disconnected = false;
        for _ in 0..32 {
            let Some(stream) = &self.session_stream else { break };
            match stream.poll() {
                Ok(Some(Update::AccessDenied)) => { self.deny_session_stream(); return; }
                Ok(Some(Update::Resync)) => { self.stream_turns.clear(); self.stream_completed.clear(); self.stream_needs_resync = true; },
                Ok(Some(Update::Event(event))) => {
                    let kind = event["eventType"].as_str().unwrap_or("");
                    if kind == "sessionUpdated" { self.stream_needs_resync = true; }
                    if matches!(kind, "turnUpdated" | "turnCompleted") {
                        let turn = &event["turn"];
                        if let Some(id) = turn["turnId"].as_str().filter(|id| !id.is_empty()) {
                            if kind == "turnUpdated" && self.stream_completed.contains(id) { continue; }
                            if kind == "turnCompleted" && (self.stream_completed.contains(id) || self.stream_completed.len() < 32) { self.stream_completed.insert(id.to_owned()); }
                            if let Some(existing) = self.stream_turns.iter_mut().find(|row| row["turnId"].as_str() == Some(id)) {
                                if existing != turn { *existing = turn.clone(); self.stream_dirty = true; }
                            } else if self.stream_turns.len() < 32 { self.stream_turns.push(turn.clone()); self.stream_dirty = true; }
                            else { self.stream_needs_resync = true; }
                        } else { self.stream_needs_resync = true; }
                    }
                }
                Ok(None) => break,
                Err(()) => { disconnected = true; self.stream_needs_resync = true; break; }
            }
        }
        if disconnected { self.session_stream = None; self.session_stream_failed(); }
        if self.stream_dirty && self.scroll == 0 && !self.history_loading && self.body.is_empty() { self.overlay_stream_turns(); self.stream_dirty = false; }
        if self.stream_needs_resync && !self.history_loading && self.scroll == 0 && self.action.is_none() {
            if let Some(id) = self.opened_session.clone() {
                match &self.route {
                    MachineRoute::Local => { if self.refresh_work.send(Command::History(self.generation, id, None)).is_ok() { self.history_loading = true; self.history_refreshing = true; self.stream_needs_resync = false; } },
                    MachineRoute::Server(node) => { self.action = Some(LocalAction::History(node.clone(), id, None, self.generation)); self.history_loading = true; self.stream_needs_resync = false; },
                    MachineRoute::Lan(_) => {}
                }
            }
        }
    }
    fn session_stream_failed(&mut self) {
        let delay = match self.stream_retry_failures { 0 => 1, 1 => 2, _ => 4 };
        self.stream_retry_failures = self.stream_retry_failures.saturating_add(1);
        self.stream_retry_at = std::time::Instant::now() + std::time::Duration::from_secs(delay);
    }
    /// Re-read only the visible local transcript; this never attaches or resumes a writer.
    pub(crate) fn refresh_history_if_due(&mut self, visible: bool) {
        self.refresh_history_at(visible, std::time::Instant::now());
    }
    fn refresh_history_at(&mut self, visible: bool, now: std::time::Instant) {
        if !visible || self.machine || self.picker || self.create.visible
            || self.route != MachineRoute::Local || self.history_loading
            || !self.body.is_empty() || self.scroll > 0 || now < self.history_next_refresh { return; }
        if let Some(id) = self.opened_session.clone() {
            if self.refresh_work.send(Command::History(self.generation, id, None)).is_ok() {
                self.history_loading = true; self.history_refreshing = true;
                self.history_next_refresh = now + std::time::Duration::from_secs(5);
            }
        }
    }
    fn history_error(&mut self, message: String, background: bool, older: bool, clears: bool) {
        if clears {
            self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = true;
            self.history_cursor = None;
            self.history_refresh_failed = false;
            self.body = message;
            return;
        }
        if background || older {
            // Keep the transcript, cursor and scroll position. A transport
            // hiccup while paging is not a reason to throw away what was read.
            self.history_refresh_failed = true;
            // Node's bounded provider call can outlive an HTTP timeout; do not pile on retries.
            self.history_next_refresh = std::time::Instant::now() + std::time::Duration::from_secs(125);
        } else { self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = true; self.body = message; }
    }
    pub(crate) fn update(&mut self) {
        while let Ok(reply) = self.identity_rx.try_recv() {
            if self.identity_inflight == Some(reply.epoch) { self.identity_inflight = None; }
            if reply.epoch == self.identity_epoch && self.local_identity_available { self.identity_match = reply.matched; self.identity_checked_at = Some(std::time::Instant::now()); self.identity_needs_check = false; }
        }
        if let Some(at) = self.identity_checked_at {
            if at.elapsed() >= std::time::Duration::from_secs(60) {
                self.identity_checked_at = None;
                self.identity_match = None;
                self.identity_needs_check = true;
            } else if at.elapsed() >= std::time::Duration::from_secs(45) && self.identity_inflight.is_none() {
                self.identity_needs_check = true;
            }
        }
        self.queue_identity_check();
        self.apply_identity_filter();
        if let Some((id, remote)) = self.create.poll() {
            let expected = remote
                .clone()
                .map(MachineRoute::Server)
                .unwrap_or(MachineRoute::Local);
            if self.route == expected && self.draft.is_empty() && !self.pending_send {
                self.created_session = Some(id);
                self.machine = false;
                self.generation += 1;
                self.query.clear();
                self.body = "Loading created Session…".into();
                if let Some(node) = remote {
                    self.remote_loading = true;
                    self.action = Some(LocalAction::Inventory(node, None, self.generation));
                } else {
                    let _ = self.work.send(Command::Inventory(self.generation));
                }
            } else {
                self.body = "Session created on previous Machine".into();
            }
        }
        while let Ok(reply) = self.lan_rx.try_recv() {
            match reply {
                LanReply::Peers(Ok(ids)) => {
                    self.lan_busy = false;
                    // Cross-machine Sessions go through the Server (ADR-0023 §11).
                    // Discovery still runs so the status stays honest, but LAN
                    // peers no longer become selectable machine entries.
                    self.lan_status = if ids.is_empty() {
                        "No LAN peers".into()
                    } else {
                        "LAN discovery only".into()
                    };
                    self.lan_peers.clear();
                }
                LanReply::Peers(Err(error)) => {
                    self.lan_busy = false;
                    self.lan_peers.clear();
                    self.lan_status = if error.starts_with("HTTP 404:") {
                        "LAN unsupported"
                    } else {
                        "LAN unavailable"
                    }
                    .into();
                }
                LanReply::Inventory(id, g, result)
                    if self.route == MachineRoute::Lan(id.clone()) && self.generation == g =>
                {
                    match result.and_then(|v| {
                        if v["source"] != "lan" || v["serverNodeId"] != id {
                            return Err("Invalid LAN identity".into());
                        }
                        let rows = crate::tui_local_node::parse_rows(&v)?;
                        Ok((rows, v))
                    }) {
                        Ok((rows, v)) => {
                            self.inventory = Some(LocalInventory {
                                machine_id: id.clone(),
                                machine_name: format!("LAN {}", single_line(&id)),
                                rows,
                                stale: v["inventoryStale"] == true,
                            });
                            self.body = "Select a Session".into();
                            if v["sourceComplete"] != true {
                                self.body
                                    .push_str("\nSource completeness unknown or incomplete");
                            }
                            if v["transportStale"] == true {
                                self.body.push_str("\nTransport is stale");
                            }
                            if v["inventoryStale"] == true {
                                self.body.push_str("\nInventory is stale");
                            }
                        }
                        Err(e) => {
                            self.inventory = None;
                            self.body = format!("LAN inventory unavailable: {}", self.error_info(&e));
                        }
                    }
                }
                LanReply::Usage(id, g, result)
                    if self.route == MachineRoute::Lan(id.clone()) && self.generation == g =>
                {
                    self.set_usage(result.and_then(|v| {
                        if v["source"] != "lan" || v["serverNodeId"] != id { return Err("Invalid LAN identity".into()); }
                        crate::tui_machine::usage_rows(&id, &v)
                    }), "LAN usage unavailable");
                }
                LanReply::History(id, g, result)
                    if self.route == MachineRoute::Lan(id.clone()) && self.generation == g =>
                {
                    self.history_turns.clear(); self.clear_history_layout(); self.history_cache_dirty = true;
                    self.body = match result { Ok(v) => match v.as_array() { Some(rows) => { self.history_turns = rows.clone(); self.history_cache_dirty = true; String::new() }, None => "Invalid Session history".into() }, Err(e) => format!("LAN history unavailable: {}", self.error_info(&e)) };
                    self.scroll = 0;
                }
                _ => {}
            }
        }
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Inventory(g, Ok(v))
                    if self.route == MachineRoute::Local && self.generation == g =>
                {
                    self.body = if v.stale {
                        "Local inventory is stale"
                    } else {
                        "Select a Session"
                    }
                    .into();
                    if self.local_machine_id.as_ref().is_some_and(|id| id != &v.machine_id) { self.history_turns.clear(); self.clear_history_layout(); }
                    if self.local_machine_id.as_deref() != Some(v.machine_id.as_str()) || self.local_identity_available == v.stale {
                        self.identity_epoch = self.identity_epoch.wrapping_add(1);
                        self.identity_match = None;
                        self.identity_needs_check = true;
                    }
                    self.local_identity_available = !v.stale;
                    self.local_machine_id = Some(v.machine_id.clone());
                    self.queue_identity_check();
                    self.local_machine_name = Some(v.machine_name.clone());
                    self.inventory = Some(v);
                    self.selected = 0;
                    self.sync_opened_selection();
                    if let Some(id) = self.created_session.take() {
                        self.query.clear();
                        if let Some(row) = self.inventory.as_ref().and_then(|v| v.rows.iter().find(|row| row.id == id)) {
                            let project = if row.project.trim().is_empty() { "Other".to_string() } else { single_line(&row.project) };
                            self.collapsed_projects.remove(&project);
                        }
                        if let Some(index) = self
                            .inventory
                            .as_ref()
                            .and_then(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).iter().position(|item| matches!(item, SessionItem::Row(row) if row.id == id)))
                        {
                            self.selected = index;
                            self.open_selected();
                        } else {
                            self.body = "Created Session not yet in inventory · refresh".into();
                        }
                    }
                }
                Reply::Inventory(g, Err(e))
                    if self.route == MachineRoute::Local && self.generation == g =>
                {
                    self.local_identity_available = false;
                    self.identity_epoch = self.identity_epoch.wrapping_add(1);
                    self.identity_needs_check = true;
                    self.identity_match = None;
                    self.body = format!("Local Node unavailable: {}", self.error_info(&e))
                }
                Reply::Usage(sequence, result) if self.usage_inflight.is_some_and(|(active, _)| active == sequence) => {
                    let current_scope = self.usage_inflight.take().is_some_and(|(_, epoch)| epoch == self.usage_epoch);
                    if current_scope && self.route == MachineRoute::Local && self.machine && !self.machine_sessions {
                        match result {
                            Ok((host, usage)) => {
                                let name = host["displayName"].as_str().unwrap_or("Local machine");
                                self.set_usage(crate::tui_machine::usage_rows(name, &usage), "Usage unavailable");
                            },
                            Err(e) => { self.machine_usage = None; self.machine_body = format!("Usage unavailable: {}", self.error_info(&e)); }
                        }
                    }
                    let pending = std::mem::take(&mut self.usage_manual_pending);
                    if pending && self.route == MachineRoute::Local && self.machine && !self.machine_sessions {
                        self.request_local_usage(true);
                    }
                }
                Reply::QueueCheck(g,result) if g == self.generation => { self.pending_status=match result { Ok(v) if v["state"]=="queued" => "Receipt: queued · execution unknown".into(), Ok(_) => "Receipt: outcome unknown".into(), Err(e)=>self.error_info(&e) }; }
                Reply::Queued(g, result) if g == self.generation => { match result { Ok((rows,total))=>{self.queued_records=rows;self.queued_total=total}, Err(e)=>self.pending_status=self.error_info(&e) } }
                Reply::Pending(g, result) if g == self.generation => {
                    match result {
                        Ok(Some(v)) => {
                            self.pending_send = true;
                            self.learn_pending_scope(&v);
                            if self.draft.is_empty() && self.opened_session.as_deref() == v["sessionId"].as_str() { self.draft = v["text"].as_str().unwrap_or("").to_string(); self.draft_cursor = Default::default(); }
                            self.pending_status = "Pending send · Ctrl-G".into();
                        }
                        Ok(None) => { self.pending_send = false; self.clear_pending_scope(); }
                        Err(e) => { self.pending_send = true; if self.forget_scope.is_none() { self.forget_scope = self.pending_scope.clone(); } self.pending_status = self.error_info(&e); }
                    }
                }
                Reply::Send(g, result) if g == self.generation => {
                    match result {
                        Ok(_) => { self.pending_send = true; self.pending_status = "Checking receipt…".into(); if let Some(id) = self.opened_session.clone() { let _ = self.work.send(Command::Config(self.generation, id)); } if let Some(machine) = self.local_machine_id.clone() { let _ = self.work.send(Command::Receipt(self.generation, machine)); } let _ = self.work.send(Command::Pending(self.generation)); }
                        Err((true, _e)) => { self.pending_send = true; self.pending_status = "Outcome unknown · checking receipt".into(); if let Some(id) = self.opened_session.clone() { let _ = self.work.send(Command::Config(self.generation, id)); } if let Some(machine) = self.local_machine_id.clone() { let _ = self.work.send(Command::Receipt(self.generation, machine)); } let _ = self.work.send(Command::Pending(self.generation)); }
                        Err((false, e)) => { self.pending_send = false; self.clear_pending_scope(); self.pending_status = self.error_info(&e); let _ = self.work.send(Command::Pending(self.generation)); }
                    }
                }
                Reply::Forget(g, result) if g == self.generation => {
                    self.forget_armed = false;
                    match result {
                        Ok(()) => { self.pending_send = false; self.clear_pending_scope(); self.pending_status = "Forgot pending · draft kept".into(); },
                        Err(e) => { self.pending_send = true; if self.forget_scope.is_none() { self.forget_scope = self.pending_scope.clone(); } self.pending_status = self.error_info(&e); }
                    }
                }
                Reply::Receipt(g, result) if g == self.generation => {
                    match result {
                        Ok(v) if v["receipt"]["state"] == "not_dispatched" && matches!(v["pending"]["transport"].as_str(), Some("live" | "dormant" | "nativeCommand")) => {
                            self.pending_send = false; self.clear_pending_scope(); self.forget_armed = false;
                            self.pending_status = "Not sent · draft kept".into();
                        },
                        Ok(v) if v["pending"]["transport"] == "nativeQueue" && v["receipt"]["state"] == "queued" => {
                            self.pending_send = false; self.clear_pending_scope(); self.forget_armed = false;
                            let same_target = self.receipt_matches_view(&v["pending"]);
                            self.forget_parked_draft(&v["pending"]);
                            if same_target && v["pending"]["text"].as_str() == Some(self.draft.as_str()) { self.draft.clear(); self.draft_cursor = Default::default(); }
                            self.pending_status = "Queued · execution status unknown".into();
                            if same_target && let (Some(machine),Some(session))=(self.local_machine_id.clone(),self.opened_session.clone()) { let _=self.refresh_work.send(Command::Queued(self.generation,machine,session)); }
                        },
                        Ok(v) if v["receipt"]["state"] == "terminal" && matches!(v["receipt"]["turn"]["status"].as_str(), Some("completed" | "failed" | "cancelled")) => {
                            self.pending_send = false; self.clear_pending_scope();
                            let same_target = self.receipt_matches_view(&v["pending"]);
                            self.forget_parked_draft(&v["pending"]);
                            if same_target && v["pending"]["text"].as_str() == Some(self.draft.as_str()) { self.draft.clear(); self.draft_cursor = Default::default(); }
                            self.pending_status = if same_target { "Receipt complete" } else { "Other Session complete · draft preserved" }.into();
                            // Keep one history request in flight across both workers. The
                            // periodic read will follow a completed in-flight read; issuing
                            // another here could let an older snapshot overwrite the newer one.
                            if same_target && !self.history_loading {
                                if let Some(id) = self.opened_session.clone() {
                                    self.history_loading = true;
                                    self.history_refreshing = true;
                                    let _ = self.work.send(Command::History(self.generation, id, None));
                                }
                            }
                        },
                        Ok(v) => {
                            self.pending_send = true; self.forget_armed = false;
                            self.learn_pending_scope(&v["pending"]);
                            self.pending_status = format!("{} · Ctrl-X twice to forget", single_line(v["receipt"]["state"].as_str().unwrap_or("unknown")));
                        },
                        Err(e) => {
                            // The receipt itself failed: keep the original pending
                            // identity so it can still be checked and released, and
                            // never infer that the message was not sent.
                            self.pending_send = true; self.forget_armed = false;
                            if self.forget_scope.is_none() { self.forget_scope = self.pending_scope.clone(); }
                            self.pending_status = self.error_info(&e);
                        },
                    }
                }
                Reply::Progress(g, id, result) if g == self.generation && self.opened_session.as_deref() == Some(id.as_str()) => {
                    self.apply_progress(result.ok());
                }
                Reply::Config(g, id, result) if g == self.generation && self.route == MachineRoute::Local && self.opened_session.as_deref() == Some(id.as_str()) => {
                    match result { Ok(value) => { self.options.config = value; if self.pending_status == "Updating options…" { self.pending_status.clear(); } }, Err(_) => self.pending_status = "Session options unavailable".into() }
                }
                Reply::DeliveryOptions(g, id, result) if g == self.generation && self.route == MachineRoute::Local && self.opened_session.as_deref() == Some(id.as_str()) => {
                    self.send_allowed = false; self.delivery_mode = "readOnly".into();
                    if let Ok(v) = result {
                        if v["sessionId"] == id {
                            match v["mode"].as_str() {
                                Some("live") => { self.delivery_mode = "live".into(); self.send_allowed = true; },
                                Some("dormant") if v["reason"] == "requiresReadOnlyPolicyConsent" => { self.delivery_mode = "dormant".into(); self.send_allowed = true; },
                                Some("nativeQueue") if v["provider"] == "codex" => { self.delivery_mode = "nativeQueue".into(); self.send_allowed = true; },
                                _ => {}
                            }
                        }
                    }
                }
                Reply::History(g, cursor, result)
                    if g == self.generation && self.route == MachineRoute::Local =>
                {
                    self.history_loading = false;
                    let background = std::mem::take(&mut self.history_refreshing);
                    self.history_next_refresh = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    match result {
                        Ok(v) => {
                            let parsed: Result<pharos_api::SessionHistoryPage, _> = serde_json::from_value(v);
                            match parsed {
                                Ok(page) if page.capabilities.read_history => {
                                    let mut older = serde_json::to_value(page.turns).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                                    let mut keep_cursor = false;
                                    if cursor.is_some() { older = prepend_history(older, &mut self.history_turns); self.history_has_older_pages = true; }
                                    else if background && self.history_has_older_pages {
                                        if let Some(index) = older.first().and_then(|first| self.history_turns.iter().position(|t| t["turnId"] == first["turnId"])) {
                                            let mut prefix = self.history_turns[..index].to_vec(); prefix.extend(older); older = prefix; keep_cursor = index > 0;
                                        } else { self.history_has_older_pages = false; }
                                    }
                                    if self.scroll > 0 { self.capture_history_anchor(); }
                                    if self.history_turns != older { self.history_turns = older; self.history_cache_dirty = true; self.stream_dirty = true; }
                                    if !keep_cursor { self.history_cursor = page.next_cursor; }
                                    self.history_refresh_failed = false;
                                    self.body.clear();

                                }
                                Ok(_) => self.history_error("History unavailable".into(), background, cursor.is_some(), false),
                                Err(_) => self.history_error("Invalid history page".into(), background, cursor.is_some(), false),
                            }
                        }
                        Err(e) => { let clears = history_error_clears_content(&e); let reason = self.error_info(&e); self.history_error(format!("History unavailable: {reason}"), background, cursor.is_some(), clears); },
                    }
                }
                _ => {}
            }
        }
    }
    fn clear_history_layout(&mut self) {
        self.history_prepare.invalidate(); self.history_rendered = None;
        self.history_prepared_key = None; self.history_requested_key = None;
        self.history_snapshot = std::sync::Arc::from([]); self.history_anchor = None; self.history_cache_dirty = true;
    }
    fn ensure_history_cache(&mut self) -> bool {
        use crate::tui_history_prepare::PrepareKey;
        if self.history_cache_dirty {
            self.history_revision = self.history_revision.wrapping_add(1);
            self.history_snapshot = std::sync::Arc::from(self.history_turns.clone());
            self.history_cache_dirty = false;
        }
        let scope = format!("{:?}:{:?}:{:?}:{:?}:{:?}", self.route, self.local_machine_id, self.identity_scope, self.stream_tenant, self.opened_session);
        let key = PrepareKey { scope, generation:self.generation, revision:self.history_revision,
            width:crate::tui_layout::object_title_inner(self.history_rect).width,
            theme:crate::tui_conversation::theme_key(), fold:self.history_fold_revision };
        if self.history_prepared_key.as_ref() == Some(&key) { return true; }
        let same_layout = |a: &PrepareKey, b: &PrepareKey| a.scope == b.scope && a.generation == b.generation && a.width == b.width && a.theme == b.theme && a.fold == b.fold;
        if self.history_prepared_key.as_ref().is_some_and(|old| old.scope != key.scope || old.generation != key.generation) {
            self.history_rendered = None; self.history_prepared_key = None;
        }
        // A stream may produce revisions faster than a cold layout can finish.
        // Let the compatible in-flight revision finish, then request the latest.
        // Never relabel that result as a newer revision or reuse across scopes.
        let inflight = self.history_requested_key.as_ref().filter(|requested| self.history_prepared_key.as_ref() != Some(*requested)).cloned();
        if let Some(requested) = inflight.filter(|requested| same_layout(requested, &key)) {
            if let Some(result) = self.history_prepare.poll(&requested) {
                if let Ok(rendered) = result {
                    self.history_rendered = Some(rendered);
                    self.history_prepared_key = Some(requested.clone());
                    return requested == key;
                }
                self.history_requested_key = None;
            } else { return false; }
        }
        self.history_prepare.request(key.clone(), self.history_snapshot.clone(), self.transcript_state.clone(), crate::tui_style::palette_snapshot());
        self.history_requested_key = Some(key);

        false
    }
    fn place_composer_cursor(&mut self, pos: Position) {
        let inner = Rect::new(self.composer_rect.x.saturating_add(1), self.composer_rect.y.saturating_add(2), self.composer_rect.width.saturating_sub(2), self.composer_rect.height.saturating_sub(3));
        if !inner.contains(pos) { return; }
        let layout = crate::tui_input::layout(&self.draft, usize::from(inner.width), &self.draft_cursor);
        let start = layout.visible_start(usize::from(inner.height));
        let byte = layout.byte_at(usize::from(pos.x-inner.x), usize::from(pos.y-inner.y), start);
        self.draft_cursor.set_byte(&self.draft, byte);
    }
    fn history_notice(&self) -> Option<String> {
        if self.history_refresh_failed { Some("Refresh failed".into()) }
        else if !self.pending_status.is_empty() { Some(single_line(&self.pending_status)) }
        else if self.stream_retry_failures >= 4 { Some("Live updates paused · r refresh".into()) }
        else { None }
    }
    fn history_affixes(&self) -> (Vec<ratatui::text::Line<'static>>, Vec<ratatui::text::Line<'static>>) {
        let mut prefix = Vec::new();
        if let Some(notice) = self.history_notice() { prefix.push(ratatui::text::Line::styled(notice, crate::tui_style::muted())); }
        let mut suffix = Vec::new();
        if self.queued_total > 0 { suffix.push(ratatui::text::Line::raw(format!("Queue records: {} shown / {} saved · Ctrl-B details · Ctrl-G receipt", self.queued_records.len(), self.queued_total))); }
        for row in &self.queued_records {
            let pending = &row["pending"]; let receipt = &row["receipt"];
            let elapsed = pending["createdAtMs"].as_i64().map(|t| ((time::OffsetDateTime::now_utc().unix_timestamp_nanos()/1_000_000) as i64).saturating_sub(t).max(0)/60_000);
            let age = elapsed.map(|m| format!("{m} min since submit")).unwrap_or_else(|| "time unknown".into());
            suffix.push(ratatui::text::Line::default());
            suffix.push(ratatui::text::Line::raw(format!("Queued · {age} · execution unknown")));
            if self.queue_expanded { suffix.push(ratatui::text::Line::raw(format!("Request: {} · Submission: {}", safe(pending["requestId"].as_str().unwrap_or("—")), safe(receipt["submissionId"].as_str().unwrap_or("—"))))); }
            let message = pending["text"].as_str().unwrap_or("");
            if self.queue_expanded { for line in message.lines() { suffix.push(ratatui::text::Line::raw(safe(line))); } }
            else { suffix.push(ratatui::text::Line::raw(truncate_line(&single_line(message.lines().next().unwrap_or("")), usize::from(self.history_rect.width.saturating_sub(2))))); }
        }
        (prefix, suffix)
    }
    fn capture_history_anchor(&mut self) {
        if self.history_anchor.is_some() { return; }
        let top = self.history_bottom.saturating_sub(self.scroll);
        let (prefix, suffix) = self.history_affixes();
        let anchor = self.history_rendered.as_ref().and_then(|rendered| {
            let prefix_rows = rendered.viewport(&prefix, &suffix, 0, 0, rendered.width()).prefix_rows;
            top.checked_sub(prefix_rows).and_then(|row| rendered.anchor_at(row))
        });
        self.history_anchor = Some((anchor, top));
    }
    fn preserve_history_top(&mut self, _old_top: usize) {
        self.capture_history_anchor();
        self.history_fold_revision = self.history_fold_revision.wrapping_add(1);
    }
    fn check_receipt(&mut self) {
        // Always check the original send: its machine comes from the pending
        // record, and the worker re-reads that record for session and request.
        let scope = self.pending_scope.clone().or_else(|| self.forget_scope.clone());
        self.forget_scope = scope;
        let machine = self.pending_scope.as_ref().map(|scope| scope[0].clone()).or_else(|| self.local_machine_id.clone());
        if let Some(machine)=machine {
            if !self.pending_send { if let (Some(session),Some(id))=(self.opened_session.clone(),self.queued_records.last().and_then(|r|r["pending"]["requestId"].as_str())) {let _=self.work.send(Command::QueueCheck(self.generation,machine,session,id.to_string()));return;} }
            let _=self.work.send(Command::Receipt(self.generation,machine));
        }
    }
    pub(crate) fn cancel_pending_forget(&mut self) { self.forget_armed = false; }
    pub(crate) fn set_recent_limits(&mut self, limits: (usize, usize)) {
        if self.recent_limits != limits {
            self.recent_limits = limits;
            self.sync_opened_selection();
        }
    }
    pub(crate) fn set_image_providers(&mut self, names: &[&str]) { self.image_providers = names.iter().map(|s| s.to_ascii_lowercase()).collect(); }
    pub(crate) fn visible_provider_slots(&self) -> Vec<(String, Rect, String)> { if self.picker || self.create.visible || self.options.open || self.dormant_consent || self.diagnostic_open { Vec::new() } else { self.image_slots.clone() } }
    fn supports_image(&self, provider: &str) -> bool { self.image_providers.iter().any(|name| name.eq_ignore_ascii_case(provider)) }
    fn draw_diagnostic(&self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        if self.diagnostic_open {
            let width=area.width.min(70); let height=area.height.min(10);
            let modal=Rect::new(area.x+(area.width-width)/2,area.y+(area.height-height)/2,width,height);
            frame.render_widget(ratatui::widgets::Clear,modal);
            frame.render_widget(Paragraph::new(self.diagnostic.as_str()).wrap(Wrap { trim:false }).block(crate::tui_style::dialog("Details · Esc")),modal);
        }
    }
    fn error_info(&mut self, raw: &str) -> String {
        self.diagnostic = safe(raw);
        let kind = if let Some(code) = raw.strip_prefix("HTTP ").and_then(|v| v.get(..3)).and_then(|v| v.parse::<u16>().ok()) {
            crate::tui_status::http_error(code, false)
        } else { crate::tui_status::ErrorKind::Other };
        format!("{} · F9 Details", crate::tui_status::error_title(kind))
    }
    fn submit_draft(&mut self, transport: &str) {
        if let (MachineRoute::Server(node), Some(id)) = (self.route.clone(), self.opened_session.clone()) {
            if self.draft.trim().is_empty() || self.pending_send { return; }
            self.pending_send = true;
            self.pending_status = "Sending…".into();
            self.action = Some(LocalAction::RemoteSend(node, id, self.draft.clone(), self.generation));
            return;
        }
        if let (Some(machine), Some(id)) = (self.local_machine_id.clone(), self.opened_session.clone()) {
            if let Err(e) = crate::tui_local_node::validate_pending_size(&machine, &id, &self.draft, transport) { self.pending_status = e; }
            else { self.pending_send = true; self.pending_status = "Sending…".into(); let _ = self.work.send(Command::Send(self.generation, machine, id, self.draft.clone(), transport.into())); }
        }
    }
    pub(crate) fn handle(&mut self, event: &Event) {
        if !matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Char('x') && k.modifiers == KeyModifiers::CONTROL) { self.forget_armed = false; }
        if self.diagnostic_open {
            if matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && matches!(k.code, KeyCode::Esc | KeyCode::F(9))) { self.diagnostic_open = false; }
            return;
        }
        if !self.diagnostic.is_empty() && !self.picker && matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::F(9)) { self.diagnostic_open = true; return; }
        if self.dormant_consent {
            match event {
                Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Esc => self.dormant_consent = false,
                Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Enter => { self.dormant_consent = false; self.submit_draft("dormant"); },
                Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                    let area = self.options.modal;
                    if m.row == area.y.saturating_add(3) && m.column >= area.x.saturating_add(1) && m.column < area.x.saturating_add(14) { self.dormant_consent=false; self.submit_draft("dormant"); }
                    else if m.row == area.y.saturating_add(3) && m.column >= area.x.saturating_add(15) && m.column < area.right() { self.dormant_consent=false; }
                }, _ => {}
            }
            return;
        }
        let options_was_open = self.options.open;
        if !self.machine && !self.picker && !self.pending_send && self.route == MachineRoute::Local {
            if let Some(patch) = self.options.handle(event) {
                if let Some(id) = self.opened_session.clone() { let _ = self.work.send(Command::PatchConfig(self.generation, id, patch)); self.pending_status = "Updating options…".into(); }
            }
            if options_was_open || self.options.open { return; }
        }
        if self.create.visible {
            self.create.handle(event);
            if self.create.take_choose_machine() {
                self.reopen_create = true;
                self.open_picker();
            }
            return;
        }
        if !self.machine && !self.picker && !self.searching && matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::F(8)) { let top = self.history_bottom.saturating_sub(self.scroll); self.transcript_state.toggle_all(); self.preserve_history_top(top); return; }
        if !self.machine && !self.picker && !self.searching && !self.queued_records.is_empty() && matches!(event, Event::Key(k) if k.kind==KeyEventKind::Press && k.code==KeyCode::Char('b') && k.modifiers==KeyModifiers::CONTROL) { self.queue_expanded=!self.queue_expanded; return; }
        if self.composer_focus && matches!(event, Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) && !self.composer_rect.contains(Position::new(mouse.column, mouse.row))) { self.composer_focus = false; }
        if self.composer_focus && !self.machine && !self.picker && !self.searching {
            match event {
                Event::Paste(text) if self.send_allowed && !self.pending_send => { let text = text.replace("\r\n", "\n"); if !text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') && self.draft.len().saturating_add(text.len()) <= 16384 { self.draft_cursor.insert(&mut self.draft, &text, 16384); } },
                Event::Key(k) if k.kind == KeyEventKind::Press => match (k.code, k.modifiers) {
                    (KeyCode::Tab, KeyModifiers::NONE) if self.send_allowed && !self.pending_send && self.draft.starts_with('/') => { if let Some(command)=self.options.complete_command(&self.draft) { self.draft=command; self.draft_cursor=Default::default(); } },
                    (KeyCode::Esc | KeyCode::Tab, _) => self.composer_focus = false,
                    (KeyCode::Char('g'), KeyModifiers::CONTROL) => self.check_receipt(),
                    (KeyCode::Char('x'), KeyModifiers::CONTROL) if self.pending_send => {
                        if let Some(scope) = self.forget_scope.clone() {
                            if self.forget_armed { self.forget_armed = false; self.forget_scope = None; self.pending_status = "Forgetting pending…".into(); let _ = self.work.send(Command::Forget(self.generation, scope)); }
                            else { self.forget_armed = true; self.pending_status = "Original may still run · Ctrl-X to forget".into(); }
                        } else { self.pending_status = "Check receipt first · Ctrl-G".into(); }
                    },
                    (KeyCode::Enter, KeyModifiers::ALT | KeyModifiers::SHIFT) if self.send_allowed && !self.pending_send => { self.draft_cursor.insert(&mut self.draft, "\n", 16384); },
                    (KeyCode::Enter, KeyModifiers::NONE) if self.send_allowed && !self.pending_send && !self.draft.trim().is_empty() && matches!(self.route, MachineRoute::Local | MachineRoute::Server(_)) => {
                        if !matches!(self.route, MachineRoute::Local) {
                            // Server-routed Sessions are relayed; slash commands and the
                            // dormant-consent flow belong to the local Node only.
                            let transport = self.delivery_mode.clone();
                            self.submit_draft(&transport);
                        } else if self.draft.trim_start().starts_with('/') {
                            if self.delivery_mode == "live" && self.draft.starts_with('/') && self.options.known_command(&self.draft) { self.submit_draft("nativeCommand"); }
                            else { self.pending_status = "Command unavailable for this Session".into(); }
                        } else if self.delivery_mode == "dormant" { self.dormant_consent = true; }
                        else { let transport = self.delivery_mode.clone(); self.submit_draft(&transport); }
                    },
                    (KeyCode::Left, KeyModifiers::NONE) => self.draft_cursor.move_left(&self.draft),
                    (KeyCode::Right, KeyModifiers::NONE) => self.draft_cursor.move_right(&self.draft),
                    (KeyCode::Home, KeyModifiers::NONE) => self.draft_cursor.move_home(&self.draft),
                    (KeyCode::End, KeyModifiers::NONE) => self.draft_cursor.move_end(&self.draft),
                    (KeyCode::Backspace, KeyModifiers::NONE) if self.send_allowed && !self.pending_send => self.draft_cursor.backspace(&mut self.draft),
                    (KeyCode::Delete, KeyModifiers::NONE) if self.send_allowed && !self.pending_send => self.draft_cursor.delete(&mut self.draft),
                    (KeyCode::Char(c), mods) if self.send_allowed && !self.pending_send && !c.is_control() && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) && self.draft.len() + c.len_utf8() <= 16384 => { self.draft_cursor.insert(&mut self.draft, &c.to_string(), 16384); },
                    _ => {}
                },
                Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => self.place_composer_cursor(Position::new(mouse.column, mouse.row)),
                _ => {}
            }
            return;
        }
        let create_click = if let Event::Mouse(mouse) = event {
            !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && self
                    .create_rect
                    .contains(Position::new(mouse.column, mouse.row))
        } else {
            false
        };
        let create_key = matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Char('c') && k.modifiers.is_empty() && !self.searching && !self.picker);
        if create_click || create_key {
            self.open_create();
            return;
        }
        if let Event::Mouse(mouse) = event {
            let pos = Position::new(mouse.column, mouse.row);
            let history_inner = crate::tui_layout::object_title_inner(self.history_rect);
            if !self.machine && !self.picker && self.body.is_empty() && mouse.kind == MouseEventKind::Down(MouseButton::Left) && history_inner.contains(pos) && !self.history_turns.is_empty() {
                let (prefix, suffix) = self.history_affixes();
                let visual_row = usize::from(pos.y - history_inner.y) + self.history_bottom.saturating_sub(self.scroll);
                if self.ensure_history_cache() { if let Some(rendered) = self.history_rendered.clone() {
                    let prefix_rows = rendered.viewport(&prefix, &suffix, 0, 0, history_inner.width).prefix_rows;
                    if let Some(row) = visual_row.checked_sub(prefix_rows) {
                        if rendered.toggle_at(row, &mut self.transcript_state) { let top = self.history_bottom.saturating_sub(self.scroll); self.preserve_history_top(top); return; }
                    }
                } }
            }
            if !self.machine && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.composer_rect.contains(pos) { self.composer_focus = true; self.place_composer_cursor(pos); return; }
            if self.machine && self.machine_sessions && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.group_toggle_rect.contains(pos) { self.toggle_all_projects(); return; }
            if self.machine && !self.machine_sessions && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.machine_details_rect.contains(pos) { self.machine_details = !self.machine_details; self.machine_scroll = 0; return; }
            if self.machine && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.machine_stats_rect.contains(pos) { self.select_machine(); return; }
            if self.machine && self.machine_sessions && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.load_more_rect.contains(pos) && self.remote_cursor.is_some() && !self.remote_loading {
                self.remote_loading = true;
                if let Some(id) = self.remote.clone() { self.action = Some(LocalAction::Inventory(id, self.remote_cursor.clone(), self.generation)); }
                return;
            }
            if self.machine && self.machine_sessions && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                if let Some((_, index)) = self.machine_session_hits.iter().find(|(rect, _)| rect.contains(pos)).copied() { self.selected = index; self.open_selected(); return; }
            }
            if !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.view_switch_rect.contains(pos) {
                if self.machine { self.open_machine_sessions(); }
                else if self.machine_sessions { self.select_machine(); }
                else { self.action = Some(LocalAction::OpenMachineSessions); }
                return;
            }
            if self.machine && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                let count = 1 + self.lan_peers.len() + self.nodes.len() + usize::from(!self.nodes_loaded);
                if let Some(index) = list_hit(self.machine_list_rect, self.machine_list.offset(), pos, count) { self.machine_focus = true; self.machine_cursor = index; self.pick(index); return; }
            }
            if !self.machine && !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.load_more_rect.contains(pos) && self.route == MachineRoute::Local && self.history_cursor.is_some() && self.pending_status.is_empty() { self.load_older(); return; }
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                    if !self.machine
                        && self.machine_sessions
                        && !self.picker
                        && self.remote_cursor.is_some()
                        && !self.remote_loading
                        && self.load_more_rect.contains(pos) =>
                {
                    self.remote_loading = true;
                    self.action = Some(LocalAction::Inventory(
                        self.remote.clone().unwrap(),
                        self.remote_cursor.clone(),
                        self.generation,
                    ));
                    return;
                }
                MouseEventKind::ScrollUp if self.picker && self.picker_rect.contains(pos) => {
                    self.picker_offset = self.picker_offset.saturating_sub(1);
                    return;
                }
                MouseEventKind::ScrollDown if self.picker && self.picker_rect.contains(pos) => {
                    let height = usize::from(self.picker_rect.height.saturating_sub(2));
                    self.picker_offset = self
                        .picker_offset
                        .saturating_add(1)
                        .min((self.nodes.len() + self.lan_peers.len() + 2).saturating_sub(height));
                    return;
                }
                MouseEventKind::Down(MouseButton::Left) if self.picker => {
                    let area = self.picker_rect.inner(ratatui::layout::Margin::new(1, 1));
                    if area.contains(pos) {
                        self.pick(self.picker_offset + usize::from(mouse.row - area.y));
                    } else {
                        self.picker = false;
                    }
                    return;
                }
                MouseEventKind::Down(MouseButton::Left) if !self.machine && self.node_rect.contains(pos) => {
                    self.open_picker();
                    return;
                }
                MouseEventKind::Down(MouseButton::Left)
                    if self.machine && self.refresh_rect.contains(pos) =>
                {
                    self.machine_usage = None;
                    self.machine_body = "Refreshing Machine…".into();
                    if let MachineRoute::Lan(id) = &self.route {
                        self.generation += 1;
                        self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
                    } else if let Some(id) = &self.remote {
                        self.generation += 1;
                        self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                    } else {
                        self.request_local_usage(true);
                    }
                }
                MouseEventKind::ScrollUp if self.machine && self.history_rect.contains(pos) => {
                    self.machine_scroll = self.machine_scroll.saturating_sub(3)
                }
                MouseEventKind::ScrollDown if self.machine && self.history_rect.contains(pos) => {
                    self.machine_scroll = self.machine_scroll.saturating_add(3)
                }
                MouseEventKind::Down(MouseButton::Left) if !self.machine => {
                    let n = self
                        .inventory
                        .as_ref()
                        .map(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).len())
                        .unwrap_or(0);
                    if let Some(index) = list_hit(self.rects[2], self.list.offset(), pos, n) {
                        self.searching = false;
                        self.selected = index;
                        self.open_selected();
                    }
                }
                MouseEventKind::ScrollUp if self.history_rect.contains(pos) => {
                    if self.scroll >= self.history_bottom { self.load_older(); }
                    else { self.scroll = self.scroll.saturating_add(3).min(self.history_bottom); }
                }
                MouseEventKind::ScrollDown if self.history_rect.contains(pos) => {
                    self.scroll = self.scroll.saturating_sub(3)
                }
                MouseEventKind::ScrollUp if !self.machine && self.rects[2].contains(pos) => {
                    self.selected = self.selected.saturating_sub(3)
                }
                MouseEventKind::ScrollDown if !self.machine && self.rects[2].contains(pos) => {
                    let n = self
                        .inventory
                        .as_ref()
                        .map(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).len())
                        .unwrap_or(0);
                    self.selected = self.selected.saturating_add(3).min(n.saturating_sub(1));
                }
                _ => {}
            }
            return;
        }
        let Event::Key(k) = event else { return };
        if k.kind != KeyEventKind::Press {
            return;
        }
        if !self.machine && !self.picker && !self.searching && self.opened_session.is_some() && k.code == KeyCode::Char('r') && k.modifiers.is_empty() {
            let denied = self.opened_session.as_ref().is_some_and(|session| self.stream_denied.as_ref().is_some_and(|(route, id)| route == &self.route && id == session));
            if !denied { self.stream_retry_failures = 0; self.stream_retry_at = std::time::Instant::now(); self.stream_needs_resync = true; }
            return;
        }
        if self.picker {
            let count = 1 + self.lan_peers.len() + self.nodes.len() + usize::from(!self.nodes_loaded);
            match k.code {
                KeyCode::Esc => self.picker = false,
                KeyCode::Up => self.picker_selected = self.picker_selected.saturating_sub(1),
                KeyCode::Down => self.picker_selected = self.picker_selected.saturating_add(1).min(count.saturating_sub(1)),
                KeyCode::Home => self.picker_selected = 0,
                KeyCode::End => self.picker_selected = count.saturating_sub(1),
                KeyCode::Enter => self.pick(self.picker_selected),
                KeyCode::Char('0') => self.pick(0),
                KeyCode::Char(c @ '1'..='9') => self.pick((c as u8 - b'0') as usize),
                _ => {}
            };
            let height = usize::from(self.picker_rect.height.saturating_sub(2)).max(1);
            if self.picker_selected < self.picker_offset { self.picker_offset = self.picker_selected; }
            if self.picker_selected >= self.picker_offset + height { self.picker_offset = self.picker_selected + 1 - height; }
            return;
        }
        if self.searching && !self.machine {
            match k.code {
                KeyCode::Esc | KeyCode::Enter => self.searching = false,
                KeyCode::Backspace => {
                    self.query.pop();
                    self.selected = 0;
                }
                KeyCode::Char(c)
                    if !c.is_control()
                        && !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.query.push(c);
                    self.selected = 0;
                }
                _ => {}
            }
            return;
        }
        if !self.machine && k.code == KeyCode::Tab && k.modifiers.is_empty() { self.composer_focus = true; return; }
        if !self.machine && k.modifiers == KeyModifiers::CONTROL && k.code == KeyCode::Char('g') { self.check_receipt(); return; }
        if k.modifiers == KeyModifiers::CONTROL && k.code == KeyCode::Char('n') { self.open_create(); return; }
        if self.machine {
            let count = 1 + self.lan_peers.len() + self.nodes.len() + usize::from(!self.nodes_loaded);
            match k.code {
                KeyCode::Tab if k.modifiers.is_empty() => { self.machine_focus = !self.machine_focus; return; },
                KeyCode::Up if self.machine_focus => { self.machine_cursor = self.machine_cursor.saturating_sub(1); return; },
                KeyCode::Down if self.machine_focus => { self.machine_cursor = self.machine_cursor.saturating_add(1).min(count.saturating_sub(1)); return; },
                KeyCode::Home if self.machine_focus => { self.machine_cursor = 0; return; },
                KeyCode::End if self.machine_focus => { self.machine_cursor = count.saturating_sub(1); return; },
                KeyCode::Enter if self.machine_focus => { self.pick(self.machine_cursor); return; },
                KeyCode::Up if !self.machine_focus && self.machine_sessions => { self.selected = self.selected.saturating_sub(1); self.machine_follow_selection = true; return; },
                KeyCode::Down if !self.machine_focus && self.machine_sessions => { let n = self.inventory.as_ref().map(|v| session_groups(&v.rows, &self.query, &self.collapsed_projects, true, None).len()).unwrap_or(0); self.selected = self.selected.saturating_add(1).min(n.saturating_sub(1)); self.machine_follow_selection = true; return; },
                KeyCode::Enter if !self.machine_focus && self.machine_sessions => { self.open_selected(); return; },
                KeyCode::Up if !self.machine_focus => { self.machine_scroll = self.machine_scroll.saturating_sub(1); return; },
                KeyCode::Down if !self.machine_focus => { self.machine_scroll = self.machine_scroll.saturating_add(1); return; },
                _ => {}
            }
        }
        if !self.machine && k.modifiers == KeyModifiers::CONTROL && k.code == KeyCode::Char('o') {
            self.load_older();
            return;
        }
        match k.code {
            KeyCode::Char('s') if self.machine => self.open_machine_sessions(),
            KeyCode::Char('o') if self.machine_sessions => self.select_machine(),
            KeyCode::Esc if self.machine_sessions && !self.machine => self.open_machine_sessions(),
            KeyCode::Char('a') if !self.machine && !self.machine_sessions => self.action = Some(LocalAction::OpenMachineSessions),
            KeyCode::Char('n') => {
                self.open_picker();
            }
            KeyCode::Char('m')
                if self.machine_sessions
                    && self.remote.is_some()
                    && self.remote_cursor.is_some()
                    && !self.remote_loading =>
            {
                self.remote_loading = true;
                self.action = Some(LocalAction::Inventory(
                    self.remote.clone().unwrap(),
                    self.remote_cursor.clone(),
                    self.generation,
                ));
            }
            KeyCode::Char('g') if self.machine && self.machine_sessions => self.toggle_all_projects(),
            KeyCode::Char('r') if self.machine => {
                self.machine_usage = None;
                self.machine_body = "Refreshing local Machine…".into();
                if let MachineRoute::Lan(id) = &self.route {
                    self.generation += 1;
                    self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
                } else if let Some(id) = &self.remote {
                    self.generation += 1;
                    self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                } else {
                    self.request_local_usage(true);
                }
            }
            KeyCode::Char('r') if matches!(self.route, MachineRoute::Lan(_)) => {
                self.generation += 1;
                self.body = "Loading Sessions…".into();
                if let MachineRoute::Lan(id) = &self.route {
                    self.lan_request(id.clone(), LanKind::Inventory, None, self.generation);
                }
            }
            KeyCode::Char('r') if self.remote.is_some() => {
                self.generation += 1;
                self.remote_cursor = None;
                self.remote_loading = true;
                self.action = Some(LocalAction::Inventory(
                    self.remote.clone().unwrap(),
                    None,
                    self.generation,
                ));
            }
            KeyCode::Char('r') => {
                self.body = "Loading local Node…".into();
                let _ = self.work.send(Command::Inventory(self.generation));
            }
            KeyCode::Up if !self.machine => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down if !self.machine => {
                let n = self
                    .inventory
                    .as_ref()
                    .map(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits).len())
                    .unwrap_or(0);
                self.selected = self.selected.saturating_add(1).min(n.saturating_sub(1));
            }
            KeyCode::Enter if !self.machine => self.open_selected(),
            KeyCode::PageUp if self.machine => {
                self.machine_scroll = self.machine_scroll.saturating_sub(10)
            }
            KeyCode::PageDown if self.machine => {
                self.machine_scroll = self.machine_scroll.saturating_add(10)
            }
            KeyCode::PageUp => self.scroll = self.scroll.saturating_add(10),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            _ => {}
        }
    }
    pub(crate) fn draw(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        self.image_slots.clear();
        if self.machine {
            let columns = crate::tui_layout::panes(area);
            frame.render_widget(crate::tui_style::sidebar(), columns[0]);
            self.machine_list_rect = columns[0];
            let mut machines = vec![format!("⌂ {}", self.local_machine_name.as_deref().map(single_line).unwrap_or_default())];
            machines.extend(self.lan_peers.iter().map(|id| format!("⇄ {}", single_line(id))));
            machines.extend(self.nodes.iter().map(|(_, name)| format!("☁︎ {}", single_line(name))));
            if !self.nodes_loaded { machines.push("Sign in to Server".into()); }
            let selected_machine = match &self.route {
                MachineRoute::Local => Some(0),
                MachineRoute::Lan(id) => self.lan_peers.iter().position(|peer| peer == id).map(|i| i + 1),
                MachineRoute::Server(id) => self.nodes.iter().position(|(node, _)| node == id).map(|i| i + 1 + self.lan_peers.len()),
            };
            let machines: Vec<_> = machines.into_iter().enumerate().map(|(i, name)| {
                let selected = Some(i) == selected_machine;
                let label = truncate_line(&format!("{} {}", if selected { "›" } else { " " }, name), usize::from(columns[0].width.saturating_sub(2)));
                ListItem::new(label).style(if selected { crate::tui_style::accent().add_modifier(Modifier::REVERSED) } else { ratatui::style::Style::default() })
            }).collect();
            self.machine_cursor = self.machine_cursor.min(machines.len().saturating_sub(1));
            self.machine_list.select(Some(self.machine_cursor));
            let machine_count = machines.len();
            frame.render_stateful_widget(List::new(machines).block(crate::tui_style::panel("").border_style(if self.machine_focus { crate::tui_style::accent() } else { crate::tui_style::muted() })).highlight_style(crate::tui_style::accent().add_modifier(Modifier::REVERSED)), columns[0], &mut self.machine_list);
            crate::tui_style::draw_scrollbar(frame, columns[0], machine_count, self.machine_list.offset(), usize::from(crate::tui_style::panel("").inner(columns[0]).height));
            let area = columns[1];
            frame.render_widget(ratatui::widgets::Block::default().style(crate::tui_style::base()), area);
            let parts = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).split(area);
            frame.render_widget(ratatui::widgets::Block::default().style(crate::tui_style::surface()), Rect::new(area.x, area.y, area.width, area.height.min(2)));
            let session_tab = if self.machine_sessions { format!(" Sessions · {} loaded ", self.inventory.as_ref().map(|v| v.rows.len()).unwrap_or(0)) } else { " Sessions ".to_owned() };
            let header = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(12),
                Constraint::Length(session_tab.chars().count().min(u16::MAX as usize) as u16),
                Constraint::Length(8),
            ])
            .split(parts[1]);
            self.view_switch_rect = header[2];
            self.machine_stats_rect = header[1];
            frame.render_widget(Paragraph::new(" Statistics ").style(if !self.machine_sessions { crate::tui_style::accent().add_modifier(Modifier::REVERSED) } else { crate::tui_style::muted() }), self.machine_stats_rect);
            frame.render_widget(Paragraph::new(session_tab).style(if self.machine_sessions { crate::tui_style::accent().add_modifier(Modifier::REVERSED) } else { crate::tui_style::muted() }), self.view_switch_rect);
            self.create_rect = header[3];
            frame.render_widget(Paragraph::new("[Create]"), self.create_rect);
            self.node_rect = Rect::new(parts[0].x.saturating_add(1), parts[0].y, parts[0].width.saturating_sub(2), parts[0].height);
            self.refresh_rect = Rect::default();
            self.history_rect = parts[2];
            let name = self
                .remote
                .as_ref()
                .and_then(|id| self.nodes.iter().find(|(n, _)| n == id))
                .map(|(_, n)| single_line(n))
                .unwrap_or_else(|| match &self.route {
                    MachineRoute::Lan(id) => format!("⇄ {}", single_line(id)),
                    _ => self.local_machine_name.as_deref().map(single_line).unwrap_or_else(|| "Local Machine".into()),
                });
            frame.render_widget(
                Paragraph::new(truncate_line(&name, usize::from(self.node_rect.width))).style(crate::tui_layout::object_title_style()),
                self.node_rect,
            );
            // The refresh shortcut remains available even when both tabs are visible.
            if self.machine_sessions { frame.render_widget(crate::tui_style::content_panel(""), parts[2]); }
            self.group_toggle_rect = Rect::default();
            if self.machine_sessions && parts[2].width >= 25 {
                let projects = self.inventory.as_ref().map(|v| v.rows.iter().map(|row| if row.project.trim().is_empty() { "Other".to_owned() } else { single_line(&row.project) }).collect::<std::collections::HashSet<_>>()).unwrap_or_default();
                let collapsed = !projects.is_empty() && projects.iter().all(|p| self.collapsed_projects.contains(p));
                let label = if collapsed { "[Expand all · g]" } else { "[Collapse all · g]" };
                let width = label.chars().count() as u16;
                self.group_toggle_rect = Rect::new(parts[2].right().saturating_sub(width + 1), parts[2].y, width, 1);
                frame.render_widget(Paragraph::new(label).style(crate::tui_style::accent()), self.group_toggle_rect);
            }
            self.machine_details_rect = Rect::default();
            let inner = parts[2].inner(ratatui::layout::Margin::new(1, 1));
            if self.machine_sessions {
                self.machine_session_hits.clear();
                let more_width = if self.remote_cursor.is_some() && self.group_toggle_rect.x > parts[2].x.saturating_add(32) { 8 } else { 0 };
                self.load_more_rect = Rect::new(self.group_toggle_rect.x.saturating_sub(more_width), parts[2].y, more_width, u16::from(more_width > 0));
                if more_width > 0 { frame.render_widget(Paragraph::new("More · m").style(crate::tui_style::accent()), self.load_more_rect); }
                let items = self.inventory.as_ref().map(|v| session_groups(&v.rows, &self.query, &self.collapsed_projects, true, None)).unwrap_or_default();
                let columns = if inner.width >= 70 { 2usize } else { 1usize };
                let width = inner.width / columns as u16;
                let mut display: Vec<(usize, usize, usize, String, bool)> = Vec::new();

                let mut row = 0usize;
                let mut column = 0usize;
                for (index, item) in items.iter().enumerate() {
                    match item {
                        SessionItem::Project(name) => {
                            if column != 0 { row += 1; column = 0; }
                            display.push((row, 0, index, format!("{} {}", if self.collapsed_projects.contains(name) { "▸" } else { "▾" }, project_label(name)), true));
                            row += 1;
                        }
                        SessionItem::Row(session) => {
                            display.push((row, column, index, session_logo_label(session, index == self.selected, usize::from(width), self.supports_image(&session.provider)), false));
                            column += 1;
                            if column == columns { row += 1; column = 0; }
                        }
                    }
                }
                let count = row + usize::from(column != 0);
                self.machine_scroll = self.machine_scroll.min(count.saturating_sub(inner.height as usize).min(u16::MAX as usize) as u16);
                if std::mem::take(&mut self.machine_follow_selection) && inner.height > 0 {
                    if let Some((selected_row, _, _, _, _)) = display.iter().find(|(_, _, index, _, _)| *index == self.selected) {
                        if *selected_row < self.machine_scroll as usize { self.machine_scroll = (*selected_row).min(u16::MAX as usize) as u16; }
                        else if *selected_row >= self.machine_scroll as usize + inner.height as usize { self.machine_scroll = selected_row.saturating_sub(inner.height as usize - 1).min(u16::MAX as usize) as u16; }
                    }
                }
                for (row, column, index, label, heading) in display {
                    if row < self.machine_scroll as usize || row >= self.machine_scroll as usize + inner.height as usize { continue; }
                    let rect = Rect::new(inner.x + column as u16 * width, inner.y + (row - self.machine_scroll as usize) as u16, width, 1);
                    frame.render_widget(Paragraph::new(label).style(if heading { crate::tui_style::accent() } else { ratatui::style::Style::default() }), rect);
                    if index != usize::MAX {
                        self.machine_session_hits.push((rect, index));
                        if let Some(SessionItem::Row(session)) = items.get(index) {
                            if self.supports_image(&session.provider) && rect.width >= 4 {
                                self.image_slots.push((session.provider.clone(), Rect::new(rect.x+2, rect.y, 2, 1), format!("machine-session:{}", session.id)));
                            }
                        }
                    }
                }
                if items.is_empty() { frame.render_widget(Paragraph::new(self.body.as_str()), inner); }
                crate::tui_style::draw_scrollbar(frame, parts[2], count, self.machine_scroll as usize, inner.height as usize);
            } else             if let Some(rows) = &self.machine_usage {
                let viewport = usize::from(inner.height);
                let content = Rect::new(inner.x, inner.y, inner.width.saturating_sub(1), inner.height);
                let total = crate::tui_machine::usage_height(rows, content.width, false);
                self.machine_scroll = self.machine_scroll.min(total.saturating_sub(viewport).min(u16::MAX as usize) as u16);
                for (provider, rect) in crate::tui_machine::visible_provider_logo_slots(rows, content, self.machine_scroll) {
                    if self.supports_image(&provider) { self.image_slots.push((provider.clone(), rect, format!("usage:{provider}"))); }
                }
                crate::tui_machine::draw_usage(frame, content, rows, self.machine_scroll, false);
                crate::tui_style::draw_scrollbar(frame, parts[2], total, usize::from(self.machine_scroll), viewport);
            } else {
                let p = Paragraph::new(self.machine_body.as_str()).wrap(Wrap { trim: false });
                let max = p.line_count(inner.width).saturating_sub(usize::from(inner.height)).min(u16::MAX as usize) as u16;
                self.machine_scroll = self.machine_scroll.min(max);
                crate::tui_style::draw_scrollbar(frame, parts[2], max as usize + usize::from(inner.height), usize::from(self.machine_scroll), usize::from(inner.height));
                frame.render_widget(p.scroll((self.machine_scroll, 0)), inner);
            }
            if self.picker {
                self.draw_picker(frame, area);
            }
            self.create.draw(frame, area);
            self.draw_diagnostic(frame, area);
            return;
        }
        let panes =
            crate::tui_layout::panes(area);
        frame.render_widget(crate::tui_style::sidebar(), panes[0]);
        let left = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(panes[0]);
        let mut providers: Vec<(&str, &str)> = Vec::new();
        if let Some(inventory) = &self.inventory {
            for row in &inventory.rows {
                if self.supports_image(&row.provider) { continue; }
                let code = crate::tui_style::provider_code(&row.provider);
                let label = provider_label(&row.provider);
                let label = if label == "Agent" { row.provider.as_str() } else { label };
                if !providers.iter().any(|&(existing, name)| existing == code && (code != "??" || name == label)) { providers.push((code, label)); }
            }
        }
        let legend_width = usize::from(left[2].width.saturating_sub(2));
        let mut legend_lines: Vec<ratatui::text::Line<'_>> = Vec::new();
        let mut spans = Vec::new();
        let mut used = 0usize;
        for (code, name) in providers {
            let entry = format!("{code} {name}");
            let width = ratatui::text::Span::raw(entry.clone()).width();
            if used > 0 && used + 2 + width > legend_width { legend_lines.push(ratatui::text::Line::from(std::mem::take(&mut spans))); used = 0; }
            if used > 0 { spans.push(ratatui::text::Span::raw("  ")); used += 2; }
            spans.push(ratatui::text::Span::styled(format!("{code} "), crate::tui_style::provider_style(name)));
            spans.push(ratatui::text::Span::raw(name.to_owned())); used += width;
        }
        if !spans.is_empty() { legend_lines.push(ratatui::text::Line::from(spans)); }
        let legend_height = legend_lines.len().min(usize::from(left[2].height.saturating_sub(2))) as u16;
        let list_rect = Rect::new(left[2].x, left[2].y.saturating_add(left[2].height.min(1)), left[2].width, left[2].height.saturating_sub(1 + legend_height));
        if legend_height > 0 {
            let legend = Rect::new(left[2].x.saturating_add(1), left[2].bottom().saturating_sub(legend_height), left[2].width.saturating_sub(2), legend_height);
            frame.render_widget(Paragraph::new(legend_lines), legend);
        }
        self.rects = [left[0], left[1], list_rect];
        self.node_rect = left[0];
        let sidebar_actions = Layout::horizontal([Constraint::Length(9), Constraint::Min(0)]).split(left[1]);
        self.create_rect = sidebar_actions[0];
        self.view_switch_rect = sidebar_actions[1];
        let draft_layout = crate::tui_input::layout(&self.draft, usize::from(panes[1].width.saturating_sub(2)), &self.draft_cursor);
        let max_composer = panes[1].height.saturating_sub(4).max(3);
        let composer_height = (draft_layout.rows.len().saturating_add(4).clamp(5, 10) as u16).min(max_composer);
        let goal_rows = u16::from(self.progress_goal.is_some());
        let todo_rows = if self.progress_todos.is_empty() { 0 } else { self.progress_todos.len().min(3) as u16 };
        let todos_height = (goal_rows + todo_rows).min(panes[1].height.saturating_sub(composer_height + 1));
        let history_parts = crate::tui_layout::conversation(panes[1], todos_height, composer_height);
        self.composer_rect = history_parts[2];
        if todos_height > 0 {
            let goal_lines = if self.progress_goal.is_some() && todos_height > 0 { 1u16 } else { 0 };
            let shown = usize::from(todos_height.saturating_sub(goal_lines));
            let hidden = self.progress_todos.len().saturating_sub(shown);
            let mut rows: Vec<ratatui::text::Line<'_>> = Vec::new();
            if let Some(goal) = self.progress_goal.as_deref().filter(|_| goal_lines == 1) {
                rows.push(ratatui::text::Line::from(vec![
                    ratatui::text::Span::styled("◎ ", crate::tui_style::accent()),
                    ratatui::text::Span::raw(truncate_line(goal, usize::from(history_parts[1].width.saturating_sub(4)))),
                ]));
            }
            rows.extend(self.progress_todos.iter().take(shown).enumerate().map(|(index, (text, status))| {
                let (mark, style) = match status.as_str() {
                    "completed" => ("✓", crate::tui_style::muted()),
                    "inProgress" | "in_progress" => ("▸", crate::tui_style::accent()),
                    _ => ("·", crate::tui_style::muted()),
                };
                let mut spans = vec![
                    ratatui::text::Span::styled(format!("{mark} "), style),
                    ratatui::text::Span::raw(truncate_line(text, usize::from(history_parts[1].width.saturating_sub(4)))),
                ];
                if index + 1 == shown && hidden > 0 {
                    spans.push(ratatui::text::Span::styled(format!(" +{hidden}"), crate::tui_style::muted()));
                }
                ratatui::text::Line::from(spans)
            }));
            frame.render_widget(Paragraph::new(rows), Rect::new(history_parts[1].x + 1, history_parts[1].y, history_parts[1].width.saturating_sub(2), todos_height));
        }
        let options_bar = Rect::new(self.composer_rect.x.saturating_add(1), self.composer_rect.y.saturating_add(1), self.composer_rect.width.saturating_sub(2), self.composer_rect.height.saturating_sub(1).min(1));
        let usage = crate::tui_context::ContextUsage::from_turn_rows(&self.history_turns);
        let composer_title = if self.pending_send { "Pending · Ctrl-G" } else if self.send_allowed && self.delivery_mode == "nativeQueue" { "External queue · Enter" } else if self.send_allowed { "Message · Enter" } else { "Read only" };
        let visible_height = usize::from(self.composer_rect.height.saturating_sub(3));
        let offset = draft_layout.visible_start(visible_height);
        frame.render_widget(crate::tui_style::input_panel(composer_title), self.composer_rect);
        let input = Rect::new(self.composer_rect.x.saturating_add(1), self.composer_rect.y.saturating_add(2), self.composer_rect.width.saturating_sub(2), visible_height as u16);
        frame.render_widget(Paragraph::new(draft_layout.rows.iter().skip(offset).take(visible_height).cloned().collect::<Vec<_>>().join("\n")), input);
        // Context occupies the composer's reserved bottom row, sharing its inset
        // and background; it does not create a third conversation surface.
        if self.composer_rect.height >= 3 && self.composer_rect.width > 2 {
            let context = Rect::new(self.composer_rect.x + 1, self.composer_rect.bottom() - 1, self.composer_rect.width - 2, 1);
            usage.render_footer(frame, context);
        }
        if self.composer_focus && visible_height > 0 && self.composer_rect.width > 2 {
            if let Some(position) = draft_layout.position(input) { frame.set_cursor_position(position); }
        }
        self.options.draw(frame, options_bar, area, &self.draft);
        self.history_rect = history_parts[0];
        let show_older = self.history_cursor.is_some() && self.route == MachineRoute::Local && self.pending_status.is_empty();
        let older_width = if show_older { self.history_rect.width.saturating_sub(2).min(15) } else { 0 };
        self.load_more_rect = Rect::new(self.history_rect.right().saturating_sub(1 + older_width), self.history_rect.y, older_width, u16::from(older_width > 0));
        frame.render_widget(Paragraph::new("[Create]"), self.create_rect);
        frame.render_widget(Paragraph::new("[All Sessions]"), self.view_switch_rect);
        let machine = self
            .inventory
            .as_ref()
            .map(|v| single_line(&v.machine_name))
            .unwrap_or_else(|| "Local Node".into());
        frame.render_widget(
            Paragraph::new(format!("{machine} ▾")),
            Rect::new(left[0].x.saturating_add(1), left[0].y, left[0].width.saturating_sub(2), left[0].height),
        );
        let rows = self
            .inventory
            .as_ref()
            .map(|v| session_groups_limited(&v.rows, &self.query, &self.collapsed_projects, self.machine && self.machine_sessions, self.pinned_session.as_ref(), self.recent_limits))
            .unwrap_or_default();
        let items: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let item = match r { SessionItem::Row(row) => ListItem::new(session_logo_label(row, i == self.selected, usize::from(list_rect.width.saturating_sub(2)), self.supports_image(&row.provider))), SessionItem::Project(name) => ListItem::new(truncate_line(&format!("{} {}", if self.collapsed_projects.contains(name) { "▸" } else { "▾" }, project_label(name)), usize::from(list_rect.width.saturating_sub(2)))).style(crate::tui_style::accent()) };
                if i == self.selected { item.style(crate::tui_style::accent().add_modifier(Modifier::REVERSED)) } else if let SessionItem::Row(row) = r { item.style(crate::tui_style::provider_style(&row.provider)) } else { item }
            })
            .collect();
        self.list.select((self.selected != usize::MAX).then_some(self.selected));
        frame.render_stateful_widget(
            List::new(items).block(crate::tui_style::panel("")),
            list_rect,
            &mut self.list,
        );
        let inner = crate::tui_style::panel("").inner(list_rect);
        for (index, item) in rows.iter().enumerate().skip(self.list.offset()).take(inner.height as usize) {
            if let SessionItem::Row(row) = item {
                if self.supports_image(&row.provider) && inner.width >= 4 {
                    self.image_slots.push((row.provider.clone(), Rect::new(inner.x+2, inner.y + (index-self.list.offset()) as u16, 2, 1), format!("sidebar-session:{}", row.id)));
                }
            }
        }
        crate::tui_style::draw_scrollbar(frame, list_rect, rows.len(), self.list.offset(), usize::from(crate::tui_style::panel("").inner(list_rect).height));
        let detail_title = if self.opened_title.is_empty() { "History".to_string() } else { self.opened_title.clone() };
        let provider = self.opened_session.as_ref().and_then(|id| self.inventory.as_ref()?.rows.iter().find(|row| &row.id == id)).map(|row| provider_label(&row.provider));
        let detail_title = provider.map(|provider| format!("{provider}: {detail_title}")).unwrap_or(detail_title);
        let history_ready = self.ensure_history_cache();
        let (prefix, suffix) = self.history_affixes();
        let title_width = self.history_rect.width.saturating_sub(2 + older_width + u16::from(older_width > 0));
        let detail_title = format!(" {}", truncate_line(&detail_title, usize::from(title_width)));
        frame.render_widget(crate::tui_layout::object_title(&detail_title), self.history_rect);
        let history_inner = crate::tui_layout::object_title_inner(self.history_rect);
        let compatible_old = self.history_prepared_key.as_ref().zip(self.history_requested_key.as_ref()).is_some_and(|(old, new)| old.scope == new.scope && old.generation == new.generation && old.width == new.width && old.theme == new.theme && old.fold == new.fold);
        let rendered = if history_ready || compatible_old { self.history_rendered.clone() } else { None };
        let count;
        if self.body.is_empty() {
            if let Some(rendered) = rendered {
                count = rendered.viewport(&prefix, &suffix, 0, 0, history_inner.width).line_count;
                let bottom = count.saturating_sub(usize::from(history_inner.height));
                self.history_bottom = bottom;
                if history_ready { if let Some((anchor, fallback)) = self.history_anchor.take() {
                    let prefix_rows = rendered.viewport(&prefix, &suffix, 0, 0, history_inner.width).prefix_rows;
                    let top = anchor.as_ref().and_then(|anchor| rendered.resolve_anchor(anchor)).map(|row| row.saturating_add(prefix_rows)).unwrap_or(fallback);
                    self.scroll = bottom.saturating_sub(top);
                } }
                self.scroll = self.scroll.min(bottom);
                let view = rendered.viewport(&prefix, &suffix, bottom.saturating_sub(self.scroll), usize::from(history_inner.height), history_inner.width);
                frame.render_widget(Paragraph::new(view.text).wrap(Wrap { trim: false }).scroll((view.scroll, 0)), history_inner);
            } else {
                let mut lines = prefix;
                lines.push(ratatui::text::Line::styled("Preparing…", crate::tui_style::muted()));
                lines.extend(suffix);
                let p = Paragraph::new(lines).wrap(Wrap { trim: false });
                count = p.line_count(history_inner.width);
                frame.render_widget(p, history_inner);
            }
        } else {
            let mut lines = prefix;
            lines.extend(self.body.lines().map(|line| ratatui::text::Line::raw(line.to_owned())));
            lines.extend(suffix);
            let p = Paragraph::new(lines).wrap(Wrap { trim: false });
            count = p.line_count(history_inner.width);
            let bottom = count.saturating_sub(usize::from(history_inner.height));
            self.history_bottom = bottom;
            self.scroll = self.scroll.min(bottom);
            frame.render_widget(p.scroll((bottom.saturating_sub(self.scroll).min(u16::MAX as usize) as u16, 0)), history_inner);
        }
        if show_older { frame.render_widget(Paragraph::new("Older · Ctrl-O").style(crate::tui_style::accent()), self.load_more_rect); }
        crate::tui_style::draw_scrollbar(frame, self.history_rect, count, self.history_bottom.saturating_sub(self.scroll), usize::from(history_inner.height));
        if self.picker {
            self.draw_picker(frame, area);
        }
        self.create.draw(frame, area);
        if self.options.open { self.options.draw(frame, options_bar, area, &self.draft); }
        self.draw_diagnostic(frame, area);
        if self.dormant_consent {
            let width=area.width.min(54); let height=area.height.min(6);
            let modal=Rect::new(area.x+(area.width-width)/2,area.y+(area.height-height)/2,width,height);
            self.options.modal=modal;
            frame.render_widget(ratatui::widgets::Clear,modal);
            frame.render_widget(Paragraph::new("Resume with on-request approval and read-only sandbox?\n\n[Confirm]     [Cancel]").block(crate::tui_style::dialog("Resume Session")),modal);
        }

    }
    fn draw_picker(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        self.picker_rect = Rect::new(
            area.x,
            area.y,
            area.width.min(45),
            area.height
                .min((self.nodes.len() + self.lan_peers.len() + 5).min(u16::MAX as usize) as u16),
        );
        let mut lines = vec!["0 Local".to_string()];
        lines.extend(
            self.lan_peers
                .iter()
                .enumerate()
                .map(|(i, id)| format!("{} LAN {}", i + 1, single_line(id))),
        );
        lines.extend(self.nodes.iter().enumerate().map(|(i, (_, name))| {
            format!(
                "{} Server {}",
                i + 1 + self.lan_peers.len(),
                single_line(name)
            )
        }));
        if !self.nodes_loaded {
            lines.push(format!(
                "{} Sign in to Server",
                1 + self.lan_peers.len() + self.nodes.len()
            ));
        }
        lines.push(single_line(&self.lan_status));
        frame.render_widget(ratatui::widgets::Clear, self.picker_rect);
        frame.render_widget(
            List::new(
                lines
                    .into_iter()
                    .enumerate()
                    .skip(self.picker_offset)
                    .map(|(i, line)| ListItem::new(line).style(if i == self.picker_selected { crate::tui_style::accent().add_modifier(Modifier::REVERSED) } else { ratatui::style::Style::default() }))
                    .collect::<Vec<_>>(),
            )
            .block(crate::tui_style::dialog("Machine")),
            self.picker_rect,
        );
    }
}
