//! Local Session browser, independent of Server authentication.
use crate::tui_local_node::{LocalInventory, LocalNode, SessionRow};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{sync::mpsc, thread};

enum Command {
    Inventory,
    Usage(bool),
    History(u64, String),
}
enum Reply {
    Inventory(Result<LocalInventory, String>),
    Usage(Result<(serde_json::Value, serde_json::Value), String>),
    History(u64, Result<serde_json::Value, String>),
}
fn safe(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}
fn single_line(value: &str) -> String {
    value.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect()
}
fn filter<'a>(rows: &'a [SessionRow], query: &str) -> Vec<&'a SessionRow> {
    let q = query.to_lowercase();
    rows.iter()
        .filter(|r| {
            q.is_empty()
                || format!("{} {} {}", r.title, r.project, r.provider)
                    .to_lowercase()
                    .contains(&q)
        })
        .collect()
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
    fn machine_mouse_scroll_and_refresh_use_machine_state() {
        let (work, commands) = mpsc::channel();
        let (_, replies) = mpsc::channel();
        let mut view = LocalView {
            work,
            replies,
            inventory: None,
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
            nodes: Vec::new(),
            nodes_loaded: false,
            remote: None,
            picker: false,
            picker_rect: Rect::default(),
            picker_offset: 0,
            node_rect: Rect::default(),
            remote_cursor: None,
            remote_loading: false,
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
        terminal.draw(|f| view.draw(f, f.area())).unwrap();
        let refresh = Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: view.refresh_rect.x,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        view.handle(&refresh);
        assert!(matches!(commands.try_recv(), Ok(Command::Usage(true))));
        view.remote = Some("node-a".into());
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
        view.set_nodes(vec![("node-b".into(), "Remote B".into())]);
        view.pick(1);
        assert!(
            matches!(view.take_action(),Some(LocalAction::Inventory(ref node,None,9)) if node=="node-b")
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
            filter(&rows, "ALPHA")
                .iter()
                .map(|v| v.id.as_str())
                .collect::<Vec<_>>(),
            ["1"]
        );
    }
}

pub(crate) enum LocalAction {
    NeedCloud,
    Inventory(String, Option<String>, u64),
    History(String, String, u64),
    Usage(String, bool, u64),
}
/// State for embedding local views in the shared terminal event loop.
pub(crate) struct LocalView {
    work: mpsc::Sender<Command>,
    replies: mpsc::Receiver<Reply>,
    inventory: Option<LocalInventory>,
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
    nodes: Vec<(String, String)>,
    nodes_loaded: bool,
    remote: Option<String>,
    picker: bool,
    picker_rect: Rect,
    picker_offset: usize,
    node_rect: Rect,
    remote_cursor: Option<String>,
    remote_loading: bool,
    load_more_rect: Rect,
    action: Option<LocalAction>,
}
impl LocalView {
    pub(crate) fn new() -> Self {
        let (work, commands) = mpsc::channel::<Command>();
        let (sender, replies) = mpsc::channel::<Reply>();
        thread::spawn(move || {
            let node = LocalNode::installed();
            while let Ok(command) = commands.recv() {
                let result = node.as_ref().map_err(Clone::clone);
                match command {
                    Command::Inventory => {
                        let _ = sender.send(Reply::Inventory(result.and_then(|n| n.inventory())));
                    }
                    Command::History(g, id) => {
                        let _ = sender.send(Reply::History(g, result.and_then(|n| n.history(&id))));
                    }
                    Command::Usage(refresh) => {
                        let _ =
                            sender
                                .send(Reply::Usage(result.and_then(|n| {
                                    Ok((n.local_host()?, n.machine_usage(refresh)?))
                                })));
                    }
                }
            }
        });
        let _ = work.send(Command::Inventory);
        Self {
            work,
            replies,
            inventory: None,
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
            nodes: Vec::new(),
            nodes_loaded: false,
            remote: None,
            picker: false,
            picker_rect: Rect::default(),
            picker_offset: 0,
            node_rect: Rect::default(),
            remote_cursor: None,
            remote_loading: false,
            load_more_rect: Rect::default(),
            action: None,
        }
    }
    pub(crate) fn take_action(&mut self) -> Option<LocalAction> {
        self.action.take()
    }
    pub(crate) fn set_nodes(&mut self, nodes: Vec<(String, String)>) {
        self.nodes_loaded = true;
        self.nodes = nodes;
    }
    pub(crate) fn remote_inventory(
        &mut self,
        node: &str,
        g: u64,
        result: Result<serde_json::Value, String>,
        append: bool,
    ) {
        if self.remote.as_deref() != Some(node) || self.generation != g {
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
        if self.remote.as_deref() == Some(node) && self.generation == g {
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
        if self.remote.as_deref() == Some(node) && self.generation == g {
            self.machine_body = match result {
                Ok(v) => crate::tui_machine::usage_lines(node, &v)
                    .map(|v| v.join("\n"))
                    .unwrap_or_else(|e| safe(&e)),
                Err(e) => format!("Usage unavailable: {}", safe(&e)),
            };
        }
    }
    fn pick(&mut self, index: usize) {
        self.picker = false;
        self.generation += 1;
        self.remote_cursor = None;
        self.remote_loading = false;
        if index == 0 {
            self.remote = None;
            self.inventory = None;
            let _ = self.work.send(Command::Inventory);
            if self.machine {
                let _ = self.work.send(Command::Usage(false));
            }
        } else if let Some((id, _)) = self.nodes.get(index - 1) {
            let id = id.clone();
            self.remote = Some(id.clone());
            self.inventory = None;
            self.body = "Loading remote Sessions…".into();
            self.remote_loading = !self.machine;
            self.action = Some(if self.machine {
                LocalAction::Usage(id, false, self.generation)
            } else {
                LocalAction::Inventory(id, None, self.generation)
            });
        } else if !self.nodes_loaded {
            self.action = Some(LocalAction::NeedCloud);
        }
    }
    pub(crate) fn select_machine(&mut self) {
        self.machine = true;
        self.generation += 1;
        if let Some(id) = &self.remote {
            self.action = Some(LocalAction::Usage(id.clone(), false, self.generation));
        } else {
            let _ = self.work.send(Command::Usage(false));
        }
    }
    pub(crate) fn select_sessions(&mut self) {
        self.machine = false;
        if let Some(id) = &self.remote {
            self.generation += 1;
            self.remote_loading = true;
            self.action = Some(LocalAction::Inventory(id.clone(), None, self.generation));
        }
    }
    fn open_selected(&mut self) {
        if let Some(row) = self
            .inventory
            .as_ref()
            .and_then(|v| filter(&v.rows, &self.query).get(self.selected).copied())
        {
            self.generation += 1;
            self.remote_loading = false;
            self.body = "Loading history…".into();
            if let Some(id) = &self.remote {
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
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Inventory(Ok(v)) if self.remote.is_none() => {
                    self.body = if v.stale {
                        "Local inventory is stale"
                    } else {
                        "Select a Session"
                    }
                    .into();
                    self.inventory = Some(v);
                    self.selected = 0;
                }
                Reply::Inventory(Err(e)) if self.remote.is_none() => {
                    self.body = format!("Local Node unavailable: {}", safe(&e))
                }
                Reply::Usage(Ok((host, usage))) if self.remote.is_none() => {
                    let name = host["displayName"].as_str().unwrap_or("Local machine");
                    self.machine_body = crate::tui_machine::usage_lines(name, &usage)
                        .map(|v| v.join("\n"))
                        .unwrap_or_else(|e| format!("Usage unavailable: {}", safe(&e)));
                }
                Reply::Usage(Err(e)) if self.remote.is_none() => {
                    self.machine_body = format!("Usage unavailable: {}", safe(&e))
                }
                Reply::History(g, Ok(v)) if g == self.generation && self.remote.is_none() => {
                    self.body = history(&v).unwrap_or_else(|e| e);
                    self.scroll = 0;
                }
                Reply::History(g, Err(e)) if g == self.generation && self.remote.is_none() => {
                    self.body = format!("History unavailable: {}", safe(&e));
                    self.scroll = 0;
                }
                _ => {}
            }
        }
    }
    pub(crate) fn handle(&mut self, event: &Event) {
        if let Event::Mouse(mouse) = event {
            let pos = Position::new(mouse.column, mouse.row);
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                    if !self.machine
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
                        .min((self.nodes.len() + 1).saturating_sub(height));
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
                    self.picker = true;
                    self.picker_offset = 0;
                    return;
                }
                MouseEventKind::Down(MouseButton::Left)
                    if self.machine && self.refresh_rect.contains(pos) =>
                {
                    self.machine_body = "Refreshing Machine…".into();
                    if let Some(id) = &self.remote {
                        self.generation += 1;
                        self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                    } else {
                        let _ = self.work.send(Command::Usage(true));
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
                        .map(|v| filter(&v.rows, &self.query).len())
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
                        .map(|v| filter(&v.rows, &self.query).len())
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
            KeyCode::Char('n') => {
                self.picker = true;
                self.picker_offset = 0;
            }
            KeyCode::Char('m')
                if self.remote.is_some()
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
                if let Some(id) = &self.remote {
                    self.generation += 1;
                    self.action = Some(LocalAction::Usage(id.clone(), true, self.generation));
                } else {
                    let _ = self.work.send(Command::Usage(true));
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
                let _ = self.work.send(Command::Inventory);
            }
            KeyCode::Up if !self.machine => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down if !self.machine => {
                let n = self
                    .inventory
                    .as_ref()
                    .map(|v| filter(&v.rows, &self.query).len())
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
            let header = Layout::horizontal([Constraint::Percentage(70), Constraint::Min(10)])
                .split(parts[0]);
            self.node_rect = header[0];
            self.refresh_rect = header[1];
            self.history_rect = parts[1];
            let name = self
                .remote
                .as_ref()
                .and_then(|id| self.nodes.iter().find(|(n, _)| n == id))
                .map(|(_, n)| single_line(n))
                .unwrap_or_else(|| "Local Machine".into());
            frame.render_widget(
                Paragraph::new(format!("{} · Choose (n)", name)),
                self.node_rect,
            );
            frame.render_widget(Paragraph::new("Refresh (r)"), self.refresh_rect);
            let p =
                Paragraph::new(self.machine_body.as_str())
                    .wrap(Wrap { trim: false })
                    .block(Block::default().borders(Borders::ALL).title(
                        if self.remote.is_some() {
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
        let history_parts = if self.remote_cursor.is_some() {
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(panes[1])
        } else {
            Layout::vertical([Constraint::Length(0), Constraint::Min(1)]).split(panes[1])
        };
        self.load_more_rect = history_parts[0];
        self.history_rect = history_parts[1];
        if self.remote_cursor.is_some() {
            frame.render_widget(Paragraph::new("Load more (m)"), self.load_more_rect);
        }
        let machine = self
            .inventory
            .as_ref()
            .map(|v| single_line(&v.machine_name))
            .unwrap_or_else(|| "Local Node".into());
        frame.render_widget(
            Paragraph::new(machine).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(if self.remote.is_some() {
                        "Machine · server"
                    } else {
                        "Machine · local"
                    }),
            ),
            left[0],
        );
        frame.render_widget(
            Paragraph::new(self.query.as_str()).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(match (self.searching, self.remote.is_some()) {
                        (true, true) => "Search loaded · Esc",
                        (false, true) => "Search loaded · /",
                        (true, false) => "Search · Esc to finish",
                        (false, false) => "Search · /",
                    }),
            ),
            left[1],
        );
        let rows = self
            .inventory
            .as_ref()
            .map(|v| filter(&v.rows, &self.query))
            .unwrap_or_default();
        let items: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                ListItem::new(format!(
                    "{} {}  {}",
                    if i == self.selected { "›" } else { " " },
                    single_line(&r.title),
                    single_line(&r.provider)
                ))
            })
            .collect();
        self.list.select(Some(self.selected));
        frame.render_stateful_widget(
            List::new(items).block(Block::default().borders(Borders::ALL).title("Sessions")),
            left[2],
            &mut self.list,
        );
        let p = Paragraph::new(self.body.as_str())
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title("History"));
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
    }
    fn draw_picker(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        self.picker_rect = Rect::new(
            area.x,
            area.y,
            area.width.min(45),
            area.height
                .min((self.nodes.len() + 4).min(u16::MAX as usize) as u16),
        );
        let mut lines = vec!["0 Local".to_string()];
        lines.extend(
            self.nodes
                .iter()
                .enumerate()
                .map(|(i, (_, name))| format!("{} {}", i + 1, single_line(name))),
        );
        if self.nodes.is_empty() {
            lines.push(
                if self.nodes_loaded {
                    "No remote machines"
                } else {
                    "1 Sign in to see remote machines"
                }
                .into(),
            );
        }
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
