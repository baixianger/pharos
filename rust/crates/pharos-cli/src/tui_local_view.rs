//! Local Session browser, independent of Server authentication.
#[path = "tui_session_create.rs"]
mod tui_session_create;
use crate::tui_local_node::{LocalInventory, LocalNode, SessionRow};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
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
enum Command {
    Inventory(u64),
    Usage(u64, bool),
    History(u64, String),
}
enum Reply {
    Inventory(u64, Result<LocalInventory, String>),
    Usage(u64, Result<(serde_json::Value, serde_json::Value), String>),
    History(u64, Result<serde_json::Value, String>),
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
fn session_label(row: &SessionRow, selected: bool, width: usize) -> String {
    let prefix = format!("{} {} ", if selected { "›" } else { " " }, session_icon(&row.provider));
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
fn visible_rows<'a>(rows: &'a [SessionRow], query: &str, recent: bool) -> Vec<&'a SessionRow> {
    let mut rows: Vec<_> = rows.iter().collect();
    if recent {
        rows.sort_by(|a, b| {
            let timestamp = |s: &str| time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok().map(|v| v.unix_timestamp_nanos());
            timestamp(&b.updated_at).cmp(&timestamp(&a.updated_at))
        });
        rows.truncate(20);
    }
    let query = query.to_lowercase();
    rows.into_iter().filter(|r| query.is_empty() || format!("{} {} {}", r.title, r.project, r.provider).to_lowercase().contains(&query)).collect()
}
fn list_hit(area: Rect, offset: usize, position: Position, count: usize) -> Option<usize> {
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    if !inner.contains(position) {
        return None;
    }
    let index = offset.checked_add(usize::from(position.y - inner.y))?;
    (index < count).then_some(index)
}
fn history(value: &serde_json::Value) -> Result<String, String> {
    let turns = value.as_array().ok_or("Invalid Session history")?;
    let mut lines = Vec::new();
    for turn in turns {
        if let Some(parts) = turn["parts"].as_array() {
            for part in parts {
                let kind = part["type"].as_str().unwrap_or("");
                if let Some(text) = part["text"].as_str() {
                    lines.push(format!("{}: {}", safe(kind), safe(text)));
                } else if kind == "toolCall" {
                    lines.push(format!(
                        "Tool: {}",
                        safe(part["name"].as_str().unwrap_or("unknown"))
                    ));
                } else if kind == "usage" {
                    if let (Some(used), Some(window)) =
                        (part["usedTokens"].as_u64(), part["contextWindow"].as_u64())
                    {
                        lines.push(format!("Context: {used} / {window} tokens"));
                    }
                } else if kind == "error" {
                    if let Some(message) = part["message"].as_str() {
                        lines.push(format!("Error: {}", safe(message)));
                    }
                }
            }
        } else if let Some(texts) = turn["assistantText"].as_array() {
            for text in texts {
                if let Some(text) = text.as_str() {
                    lines.push(safe(text));
                }
            }
        }
    }
    Ok(if lines.is_empty() {
        "No available history".into()
    } else {
        lines.join("\n\n")
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_is_bounded_sorted_and_unknown_timestamps_are_stable() {
        let rows: Vec<_> = (0..25).map(|i| SessionRow { id:i.to_string(), title:i.to_string(), project:String::new(), provider:"codex".into(), updated_at: if i < 2 { String::new() } else { format!("2026-01-{:02}T00:00:00Z", i) } }).collect();
        let recent = visible_rows(&rows, "", true);
        assert_eq!(recent.len(), 20);
        assert_eq!(recent[0].id, "24");
        assert_eq!(visible_rows(&rows, "", false).len(), 25);
        let unknown = visible_rows(&rows[..2], "", true);
        assert_eq!(unknown.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["0", "1"]);
    }
    #[test]
    fn session_row_is_single_line_and_truncated_to_terminal_width() {
        let row = SessionRow { id:"x".into(), title:"中文标题 and an exceptionally long English title".into(), project:String::new(), provider:"codex".into(), updated_at:String::new() };
        for width in [9usize, 26] {
            let label = session_label(&row, true, width);
            assert!(ratatui::text::Span::raw(label.clone()).width() <= width);
            assert!(label.starts_with("› ◇ ") && label.ends_with('…'));
            let backend = ratatui::backend::TestBackend::new(width as u16, 2);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| f.render_widget(List::new(vec![ListItem::new(label.clone())]), f.area())).unwrap();
            let shown: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
            assert!(shown.contains('◇') && shown.contains('…'));
        }
        for provider in ["codex", "claude", "agy", "cursor", "cursor-acp", "dsh", "acp", "grokbot", "opencode"] {
            assert_ne!(session_icon(provider), "·", "known Agent must have a glyph");
        }
        assert_eq!(session_icon("unrecognized"), "·");
    }
    #[test]
    fn machine_mouse_scroll_and_refresh_use_machine_state() {
        let (work, commands) = mpsc::channel();
        let (_, replies) = mpsc::channel();
        let (lan_tx, lan_rx) = mpsc::channel();
        let mut view = LocalView {
            work,
            replies,
            inventory: None,
            local_machine_id: None,
            reopen_create: false,
            selected: 0,
            query: String::new(),
            searching: false,
            body: String::new(),
            machine_body: (0..40).map(|i| format!("Line {i}\n")).collect(),
            generation: 0,
            scroll: 7,
            list: ListState::default(),
            rects: [Rect::default(); 3],
            history_rect: Rect::default(),
            refresh_rect: Rect::default(),
            machine_scroll: 0,
            machine: true,
            machine_sessions: false,
            view_switch_rect: Rect::default(),
            nodes: Vec::new(),
            nodes_loaded: false,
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
            remote_cursor: None,
            remote_loading: false,
            create: tui_session_create::SessionCreate::new(),
            create_rect: Rect::default(),
            created_session: None,
            load_more_rect: Rect::default(),
            action: None,
        };
        let backend = ratatui::backend::TestBackend::new(40, 8);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        let event = Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 2,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        view.handle(&event);
        assert_eq!(view.machine_scroll, 3);
        assert_eq!(view.scroll, 7);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE)));
        assert!(!view.machine && view.machine_sessions);
        view.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)));
        assert!(view.machine && !view.machine_sessions);
        while commands.try_recv().is_ok() {}
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        let refresh = Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: view.refresh_rect.x,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        view.handle(&refresh);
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
        view.remote_history("node-a", 8, Ok(serde_json::json!([])));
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
    fn history_shows_only_reported_context_and_sanitizes_controls() {
        let turns = serde_json::json!([{"parts": [
            {"type":"userText", "text":"hello\u{1b}[2J"},
            {"type":"usage", "usedTokens":123, "contextWindow":1000},
            {"type":"toolCall", "name":"read"}
        ]}]);
        let rendered = history(&turns).unwrap();
        assert!(rendered.contains("Context: 123 / 1000 tokens"));
        assert!(rendered.contains("Tool: read"));
        assert!(!rendered.contains('\u{1b}'));
        assert!(
            !history(&serde_json::json!([{"parts":[{"type":"usage"}]}]))
                .unwrap()
                .contains("Context:")
        );
    }
    #[test]
    fn list_hits_respect_borders_offsets_and_narrow_windows() {
        let area = Rect::new(5, 3, 10, 5);
        assert_eq!(list_hit(area, 20, Position::new(6, 4), 22), Some(20));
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
    History(String, String, u64),
    Usage(String, bool, u64),
    Create(RemoteCreateAction),
}
/// State for embedding local views in the shared terminal event loop.
pub(crate) struct LocalView {
    work: mpsc::Sender<Command>,
    replies: mpsc::Receiver<Reply>,
    inventory: Option<LocalInventory>,
    local_machine_id: Option<String>,
    reopen_create: bool,
    selected: usize,
    query: String,
    searching: bool,
    body: String,
    machine_body: String,
    generation: u64,
    scroll: u16,
    list: ListState,
    rects: [Rect; 3],
    history_rect: Rect,
    refresh_rect: Rect,
    machine_scroll: u16,
    pub(crate) machine: bool,
    machine_sessions: bool,
    view_switch_rect: Rect,
    nodes: Vec<(String, String)>,
    nodes_loaded: bool,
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
        let (work, commands) = mpsc::channel::<Command>();
        let (sender, replies) = mpsc::channel::<Reply>();
        thread::spawn(move || {
            let node = LocalNode::installed();
            while let Ok(command) = commands.recv() {
                let result = node.as_ref().map_err(Clone::clone);
                match command {
                    Command::Inventory(g) => {
                        let _ =
                            sender.send(Reply::Inventory(g, result.and_then(|n| n.inventory())));
                    }
                    Command::History(g, id) => {
                        let _ = sender.send(Reply::History(g, result.and_then(|n| n.history(&id))));
                    }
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
            replies,
            inventory: None,
            local_machine_id: None,
            reopen_create: false,
            selected: 0,
            query: String::new(),
            searching: false,
            body: "Loading local Node…".into(),
            machine_body: "Loading local Machine…".into(),
            generation: 0,
            scroll: 0,
            list: ListState::default(),
            rects: [Rect::default(); 3],
            history_rect: Rect::default(),
            refresh_rect: Rect::default(),
            machine_scroll: 0,
            machine: false,
            machine_sessions: false,
            view_switch_rect: Rect::default(),
            nodes: Vec::new(),
            nodes_loaded: false,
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
    pub(crate) fn set_nodes(&mut self, nodes: Vec<(String, String)>) {
        self.nodes_loaded = true;
        self.nodes = nodes;
    }
    fn set_route(&mut self, route: MachineRoute) {
        self.remote = match &route {
            MachineRoute::Server(id) => Some(id.clone()),
            _ => None,
        };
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
                LanKind::Usage => self.machine_body = "LAN busy · retry".into(),
                _ => self.body = "LAN busy · retry".into(),
            }
        }
    }
    pub(crate) fn open_picker(&mut self) {
        self.picker = true;
        self.picker_offset = 0;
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
                        if let Some(index) = self
                            .inventory
                            .as_ref()
                            .and_then(|v| v.rows.iter().position(|row| row.id == id))
                        {
                            self.selected = index;
                            self.open_selected();
                        } else {
                            self.body = "Created Session not yet in inventory · refresh".into();
                        }
                    }
                }
                Err(e) => self.body = safe(&e),
            },
            Err(e) => self.body = format!("Remote inventory unavailable: {}", safe(&e)),
        }
    }
    pub(crate) fn remote_history(
        &mut self,
        node: &str,
        g: u64,
        result: Result<serde_json::Value, String>,
    ) {
        if self.route == MachineRoute::Server(node.into())
            && self.remote.as_deref() == Some(node)
            && self.generation == g
        {
            self.body = match result {
                Ok(v) => history(&v).unwrap_or_else(|e| e),
                Err(e) => format!("History unavailable: {}", safe(&e)),
            };
            self.scroll = 0;
        }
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
            self.machine_body = match result {
                Ok(v) => crate::tui_machine::usage_lines(node, &v)
                    .map(|v| v.join("\n"))
                    .unwrap_or_else(|e| safe(&e)),
                Err(e) => format!("Usage unavailable: {}", safe(&e)),
            };
        }
    }
    fn open_create(&mut self) {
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
            MachineRoute::Lan(id) => format!("LAN {}", single_line(id)),
            MachineRoute::Server(id) => format!("Server {}", single_line(id)),
        };
        let remote = match &self.route {
            MachineRoute::Server(id) => Some(id.clone()),
            _ => None,
        };
        self.create.open(host, label, local, remote);
    }
    fn pick(&mut self, index: usize) {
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
        self.machine_body = "Loading Machine…".into();
        if index == 0 {
            self.set_route(MachineRoute::Local);
            let _ = self.work.send(Command::Inventory(self.generation));
            if self.machine {
                let _ = self.work.send(Command::Usage(self.generation, false));
            }
        } else if index < server_start {
            let id = self.lan_peers[index - 1].clone();
            self.set_route(MachineRoute::Lan(id.clone()));
            self.lan_request(
                id,
                if self.machine {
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
            self.remote_loading = !self.machine;
            self.action = Some(if self.machine {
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
        self.machine_sessions = false;
        self.machine = true;
        self.generation += 1;
        self.machine_body = "Loading Machine…".into();
        self.machine_scroll = 0;
        if let MachineRoute::Lan(id) = &self.route {
            self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
        } else if let Some(id) = &self.remote {
            self.action = Some(LocalAction::Usage(id.clone(), false, self.generation));
        } else {
            let _ = self.work.send(Command::Usage(self.generation, false));
        }
    }
    pub(crate) fn select_sessions(&mut self) {
        self.machine_sessions = false;
        self.load_sessions();
    }
    pub(crate) fn open_machine_sessions(&mut self) {
        self.machine_sessions = true;
        self.load_sessions();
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
    fn open_selected(&mut self) {
        if let Some(row) = self
            .inventory
            .as_ref()
            .and_then(|v| visible_rows(&v.rows, &self.query, !self.machine_sessions).get(self.selected).copied())
        {
            self.generation += 1;
            self.remote_loading = false;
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
                    self.generation,
                ));
            } else {
                let _ = self
                    .work
                    .send(Command::History(self.generation, row.id.clone()));
            }
        }
    }
    pub(crate) fn update(&mut self) {
        if let Some((id, remote)) = self.create.poll() {
            let expected = remote
                .clone()
                .map(MachineRoute::Server)
                .unwrap_or(MachineRoute::Local);
            if self.route == expected {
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
                    self.lan_status = if ids.is_empty() {
                        "No LAN peers".into()
                    } else {
                        "LAN".into()
                    };
                    self.lan_peers = ids;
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
                            self.body = format!("LAN inventory unavailable: {}", safe(&e));
                        }
                    }
                }
                LanReply::Usage(id, g, result)
                    if self.route == MachineRoute::Lan(id.clone()) && self.generation == g =>
                {
                    self.machine_body = result
                        .and_then(|v| {
                            if v["source"] != "lan" || v["serverNodeId"] != id {
                                return Err("Invalid LAN identity".into());
                            }
                            crate::tui_machine::usage_lines(&id, &v).map(|v| v.join("\n"))
                        })
                        .unwrap_or_else(|e| format!("LAN usage unavailable: {}", safe(&e)));
                }
                LanReply::History(id, g, result)
                    if self.route == MachineRoute::Lan(id.clone()) && self.generation == g =>
                {
                    self.body = result
                        .and_then(|v| history(&v))
                        .unwrap_or_else(|e| format!("LAN history unavailable: {}", safe(&e)));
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
                    self.local_machine_id = Some(v.machine_id.clone());
                    self.inventory = Some(v);
                    self.selected = 0;
                    if let Some(id) = self.created_session.take() {
                        if let Some(index) = self
                            .inventory
                            .as_ref()
                            .and_then(|v| v.rows.iter().position(|row| row.id == id))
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
                    self.body = format!("Local Node unavailable: {}", safe(&e))
                }
                Reply::Usage(g, Ok((host, usage)))
                    if self.route == MachineRoute::Local && self.generation == g =>
                {
                    let name = host["displayName"].as_str().unwrap_or("Local machine");
                    self.machine_body = crate::tui_machine::usage_lines(name, &usage)
                        .map(|v| v.join("\n"))
                        .unwrap_or_else(|e| format!("Usage unavailable: {}", safe(&e)));
                }
                Reply::Usage(g, Err(e))
                    if self.route == MachineRoute::Local && self.generation == g =>
                {
                    self.machine_body = format!("Usage unavailable: {}", safe(&e))
                }
                Reply::History(g, Ok(v))
                    if g == self.generation && self.route == MachineRoute::Local =>
                {
                    self.body = history(&v).unwrap_or_else(|e| e);
                    self.scroll = 0;
                }
                Reply::History(g, Err(e))
                    if g == self.generation && self.route == MachineRoute::Local =>
                {
                    self.body = format!("History unavailable: {}", safe(&e));
                    self.scroll = 0;
                }
                _ => {}
            }
        }
    }
    pub(crate) fn handle(&mut self, event: &Event) {
        if self.create.visible {
            self.create.handle(event);
            if self.create.take_choose_machine() {
                self.reopen_create = true;
                self.open_picker();
            }
            return;
        }
        let create_click = if let Event::Mouse(mouse) = event {
            mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && self
                    .create_rect
                    .contains(Position::new(mouse.column, mouse.row))
        } else {
            false
        };
        let create_key = matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Char('c') && !self.searching && !self.picker);
        if create_click || create_key {
            self.open_create();
            return;
        }
        if let Event::Mouse(mouse) = event {
            let pos = Position::new(mouse.column, mouse.row);
            if !self.picker && mouse.kind == MouseEventKind::Down(MouseButton::Left) && self.view_switch_rect.contains(pos) {
                if self.machine { self.open_machine_sessions(); }
                else if self.machine_sessions { self.select_machine(); }
                else { self.action = Some(LocalAction::OpenMachineSessions); }
                return;
            }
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
                MouseEventKind::Down(MouseButton::Left) if self.node_rect.contains(pos) => {
                    self.open_picker();
                    return;
                }
                MouseEventKind::Down(MouseButton::Left)
                    if self.machine && self.refresh_rect.contains(pos) =>
                {
                    self.machine_body = "Refreshing Machine…".into();
                    if let MachineRoute::Lan(id) = &self.route {
                        self.generation += 1;
                        self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
                    } else if let Some(id) = &self.remote {
                        self.generation += 1;
                        self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                    } else {
                        let _ = self.work.send(Command::Usage(self.generation, true));
                    }
                }
                MouseEventKind::ScrollUp if self.machine && self.history_rect.contains(pos) => {
                    self.machine_scroll = self.machine_scroll.saturating_sub(3)
                }
                MouseEventKind::ScrollDown if self.machine && self.history_rect.contains(pos) => {
                    self.machine_scroll = self.machine_scroll.saturating_add(3)
                }
                MouseEventKind::Down(MouseButton::Left)
                    if !self.machine && self.rects[1].contains(pos) =>
                {
                    self.searching = true
                }
                MouseEventKind::Down(MouseButton::Left) if !self.machine => {
                    let n = self
                        .inventory
                        .as_ref()
                        .map(|v| visible_rows(&v.rows, &self.query, !self.machine_sessions).len())
                        .unwrap_or(0);
                    if let Some(index) = list_hit(self.rects[2], self.list.offset(), pos, n) {
                        self.searching = false;
                        self.selected = index;
                        self.open_selected();
                    }
                }
                MouseEventKind::ScrollUp if self.history_rect.contains(pos) => {
                    self.scroll = self.scroll.saturating_add(3)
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
                        .map(|v| visible_rows(&v.rows, &self.query, !self.machine_sessions).len())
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
        if self.picker {
            match k.code {
                KeyCode::Esc => self.picker = false,
                KeyCode::Char('0') => self.pick(0),
                KeyCode::Char(c @ '1'..='9') => self.pick((c as u8 - b'0') as usize),
                _ => {}
            };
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
        match k.code {
            KeyCode::Char('s') if self.machine => self.open_machine_sessions(),
            KeyCode::Char('o') if self.machine_sessions => self.select_machine(),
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
            KeyCode::Char('/') if !self.machine => self.searching = true,
            KeyCode::Char('r') if self.machine => {
                self.machine_body = "Refreshing local Machine…".into();
                if let MachineRoute::Lan(id) = &self.route {
                    self.generation += 1;
                    self.lan_request(id.clone(), LanKind::Usage, None, self.generation);
                } else if let Some(id) = &self.remote {
                    self.generation += 1;
                    self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                } else {
                    let _ = self.work.send(Command::Usage(self.generation, true));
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
                self.generation += 1;
                self.body = "Loading local Node…".into();
                let _ = self.work.send(Command::Inventory(self.generation));
            }
            KeyCode::Up if !self.machine => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down if !self.machine => {
                let n = self
                    .inventory
                    .as_ref()
                    .map(|v| visible_rows(&v.rows, &self.query, !self.machine_sessions).len())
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
        if self.machine {
            let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(area);
            let header = Layout::horizontal([
                Constraint::Min(10),
                Constraint::Length(12),
                Constraint::Length(14),
                Constraint::Length(8),
            ])
            .split(parts[0]);
            self.view_switch_rect = header[2];
            frame.render_widget(Paragraph::new("Sessions (s)"), self.view_switch_rect);
            self.create_rect = header[3];
            frame.render_widget(Paragraph::new("[Create]"), self.create_rect);
            self.node_rect = header[0];
            self.refresh_rect = header[1];
            self.history_rect = parts[1];
            let name = self
                .remote
                .as_ref()
                .and_then(|id| self.nodes.iter().find(|(n, _)| n == id))
                .map(|(_, n)| single_line(n))
                .unwrap_or_else(|| match &self.route {
                    MachineRoute::Lan(id) => format!("LAN {}", single_line(id)),
                    _ => "Local Machine".into(),
                });
            frame.render_widget(
                Paragraph::new(format!("{} · Choose (n)", name)),
                self.node_rect,
            );
            frame.render_widget(Paragraph::new("Refresh (r)"), self.refresh_rect);
            let p = Paragraph::new(self.machine_body.as_str())
                .wrap(Wrap { trim: false })
                .block(Block::default().borders(Borders::ALL).title(
                    if self.route != MachineRoute::Local {
                        "Remote Machine"
                    } else {
                        "Local Machine"
                    },
                ));
            let lines = p
                .line_count(parts[1].width.saturating_sub(2))
                .saturating_sub(2);
            let max = lines
                .saturating_sub(parts[1].height.saturating_sub(2) as usize)
                .min(u16::MAX as usize) as u16;
            self.machine_scroll = self.machine_scroll.min(max);
            frame.render_widget(p.scroll((self.machine_scroll, 0)), parts[1]);
            if self.picker {
                self.draw_picker(frame, area);
            }
            self.create.draw(frame, area);
            return;
        }
        let panes =
            Layout::horizontal([Constraint::Percentage(35), Constraint::Min(10)]).split(area);
        let left = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(1),
        ])
        .split(panes[0]);
        self.rects.copy_from_slice(&left);
        self.node_rect = left[0];
        self.create_rect = Rect::new(
            left[0].right().saturating_sub(9),
            left[0].y,
            8.min(left[0].width),
            1,
        );
        let history_parts = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(panes[1]);
        let actions = Layout::horizontal([Constraint::Length(18), Constraint::Min(1)]).split(history_parts[0]);
        self.view_switch_rect = actions[0];
        self.load_more_rect = actions[1];
        self.history_rect = history_parts[1];
        frame.render_widget(Paragraph::new(if self.machine_sessions { "Overview (o)" } else { "All Sessions (a)" }), self.view_switch_rect);
        if self.machine_sessions && self.remote_cursor.is_some() {
            frame.render_widget(Paragraph::new("Load more (m)"), self.load_more_rect);
        }
        let machine = self
            .inventory
            .as_ref()
            .map(|v| single_line(&v.machine_name))
            .unwrap_or_else(|| "Local Node".into());
        frame.render_widget(
            Paragraph::new(machine).block(Block::default().borders(Borders::ALL).title(
                match self.route {
                    MachineRoute::Local => "Machine · local",
                    MachineRoute::Lan(_) => "Machine · LAN",
                    MachineRoute::Server(_) => "Machine · server",
                },
            )),
            left[0],
        );
        frame.render_widget(Paragraph::new("[Create]"), self.create_rect);
        frame.render_widget(
            Paragraph::new(self.query.as_str()).block(
                Block::default().borders(Borders::ALL).title(
                    match (self.searching, self.remote.is_some()) {
                        (true, true) => "Search loaded · Esc",
                        (false, true) => "Search loaded · /",
                        (true, false) => "Search · Esc to finish",
                        (false, false) => "Search · /",
                    },
                ),
            ),
            left[1],
        );
        let rows = self
            .inventory
            .as_ref()
            .map(|v| visible_rows(&v.rows, &self.query, !self.machine_sessions))
            .unwrap_or_default();
        let items: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                ListItem::new(session_label(r, i == self.selected, usize::from(left[2].width.saturating_sub(2))))
            })
            .collect();
        self.list.select(Some(self.selected));
        frame.render_stateful_widget(
            List::new(items).block(Block::default().borders(Borders::ALL).title(if self.machine_sessions { "Sessions" } else { "Recent Sessions" })),
            left[2],
            &mut self.list,
        );
        let detail_title = rows.get(self.selected).map(|row| format!("{} · {}", single_line(&row.title), single_line(&row.provider))).unwrap_or_else(|| "History".into());
        let p = Paragraph::new(self.body.as_str())
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(detail_title));
        let count = p
            .line_count(self.history_rect.width.saturating_sub(2))
            .saturating_sub(2);
        let bottom = count
            .saturating_sub(self.history_rect.height.saturating_sub(2) as usize)
            .min(u16::MAX as usize) as u16;
        frame.render_widget(
            p.scroll((bottom.saturating_sub(self.scroll), 0)),
            self.history_rect,
        );
        if self.picker {
            self.draw_picker(frame, area);
        }
        self.create.draw(frame, area);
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
                    .skip(self.picker_offset)
                    .collect::<Vec<_>>(),
            )
            .block(Block::default().borders(Borders::ALL).title("Machine")),
            self.picker_rect,
        );
    }
}
