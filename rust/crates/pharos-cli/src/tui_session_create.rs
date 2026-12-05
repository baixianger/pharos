//! Local owner API session creation, with no automatic retry after uncertain delivery.
use crate::tui_local_node::LocalNode;
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};
use serde_json::Value;
use std::{sync::mpsc, thread};

fn absolute_path(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Machine,
    Directory,
    Worktree,
    Agent,
    Confirm,
    Waiting,
    Unknown,
}
#[derive(Clone, Debug)]
pub(crate) enum RemoteCreateAction {
    Capabilities {
        generation: u64,
        node: String,
    },
    Browse {
        generation: u64,
        node: String,
        path: String,
    },
    Create {
        generation: u64,
        node: String,
        request: pharos_api::CreateSessionRequest,
    },
}
enum Command {
    Browse(u64, String, Option<String>),
    Agents(u64, String),
    Worktrees(u64, String, String),
    Create(u64, pharos_api::CreateSessionRequest),
}
enum Reply {
    Browse(u64, Result<Value, String>),
    Agents(u64, Result<Value, String>),
    Worktrees(u64, Result<Value, String>),
    Capabilities(u64, Result<Value, String>),
    Create(u64, Result<Value, String>),
}
pub(super) struct SessionCreate {
    pub visible: bool,
    choose_machine: bool,
    machine_control: Rect,
    step: Step,
    host: String,
    machine_label: String,
    local: bool,
    remote: Option<String>,
    remote_action: Option<RemoteCreateAction>,
    remote_agents: Vec<(String, String)>,
    roots: Vec<String>,
    root_picker: bool,
    roots_control: Rect,
    path: String,
    entries: Vec<(String, String)>,
    parent: Option<String>,
    list_offset: usize,
    parent_control: Rect,
    agents: Vec<(String, String)>,
    selected_agent: Option<String>,
    worktree_repo: Option<String>,
    worktree_path: String,
    worktree_branch: String,
    edit_branch: bool,
    worktree_control: Rect,
    worktree_fields: [Rect; 2],
    status: String,
    buttons: [Rect; 3],
    list: Rect,
    tx: mpsc::SyncSender<Command>,
    rx: mpsc::Receiver<Reply>,
    pending: bool,
    pending_node: Option<String>,
    reading: bool,
    unknown: bool,
    sequence: u64,
    completed: Option<(String, Option<String>)>,
}
impl SessionCreate {
    pub fn new() -> Self {
        let (tx, work) = mpsc::sync_channel(2);
        let (replies, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(command) = work.recv() {
                let node = LocalNode::installed();
                let reply = match command {
                    Command::Browse(g, host, path) => Reply::Browse(
                        g,
                        node.and_then(|n| n.create_browse(&host, path.as_deref())),
                    ),
                    Command::Agents(g, host) => {
                        Reply::Agents(g, node.and_then(|n| n.create_agents(&host)))
                    }
                    Command::Worktrees(g, host, repo) => {
                        Reply::Worktrees(g, node.and_then(|n| n.create_worktrees(&host, &repo)))
                    }
                    Command::Create(g, request) => {
                        Reply::Create(g, node.and_then(|n| n.create_session(&request)))
                    }
                };
                if replies.send(reply).is_err() {
                    break;
                }
            }
        });
        Self {
            visible: false,
            choose_machine: false,
            machine_control: Rect::default(),
            step: Step::Machine,
            host: String::new(),
            machine_label: String::new(),
            local: false,
            remote: None,
            remote_action: None,
            remote_agents: Vec::new(),
            roots: Vec::new(),
            root_picker: false,
            roots_control: Rect::default(),
            path: String::new(),
            entries: vec![],
            parent: None,
            list_offset: 0,
            parent_control: Rect::default(),
            agents: vec![],
            selected_agent: None,
            worktree_repo: None,
            worktree_path: String::new(),
            worktree_branch: String::new(),
            edit_branch: false,
            worktree_control: Rect::default(),
            worktree_fields: [Rect::default(); 2],
            status: String::new(),
            buttons: [Rect::default(); 3],
            list: Rect::default(),
            tx,
            rx,
            pending: false,
            pending_node: None,
            reading: false,
            unknown: false,
            sequence: 0,
            completed: None,
        }
    }
    pub fn open(
        &mut self,
        host: Option<String>,
        label: String,
        local: bool,
        remote: Option<String>,
    ) {
        self.visible = true;
        self.choose_machine = false;
        if self.pending {
            self.step = Step::Waiting;
            self.status = "Creating…".into();
            return;
        }
        if !self.pending {
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.step = if self.unknown {
            Step::Unknown
        } else if self.pending {
            Step::Waiting
        } else {
            Step::Machine
        };
        self.reading = false;
        self.host = host.unwrap_or_default();
        self.machine_label = label;
        self.local = local;
        self.remote = remote;
        self.remote_action = None;
        self.remote_agents.clear();
        self.roots.clear();
        self.root_picker = false;
        self.path.clear();
        self.entries.clear();
        self.parent = None;
        self.list_offset = 0;
        self.agents.clear();
        self.selected_agent = None;
        self.worktree_repo = None;
        self.worktree_path.clear();
        self.worktree_branch.clear();
        self.edit_branch = false;
        self.status = if self.unknown {
            "Creation outcome unknown · inspect Sessions".into()
        } else if !local && self.remote.is_none() {
            "Choose a Server route to create".into()
        } else if local && self.host.is_empty() {
            "Local Node not ready".into()
        } else {
            String::new()
        };
    }
    fn enqueue(&mut self, command: Command) {
        if self.tx.try_send(command).is_err() {
            self.reading = false;
            self.status = "Busy · retry".into()
        } else {
            self.reading = true;
        }
    }
    fn browse(&mut self, path: Option<String>) {
        self.status = "Loading directories…".into();
        self.entries.clear();
        self.sequence = self.sequence.wrapping_add(1);
        if let Some(node) = self.remote.clone() {
            if let Some(path) = path {
                self.reading = true;
                self.remote_action = Some(RemoteCreateAction::Browse {
                    generation: self.sequence,
                    node,
                    path,
                });
            } else {
                self.reading = false;
                self.status = "No authorized directory".into();
            }
        } else {
            self.enqueue(Command::Browse(self.sequence, self.host.clone(), path));
        }
    }
    fn next(&mut self) {
        match self.step {
            Step::Machine if self.local && !self.host.is_empty() => {
                self.step = Step::Directory;
                self.browse(None);
            }
            Step::Machine if self.remote.is_some() => {
                self.sequence = self.sequence.wrapping_add(1);
                self.reading = true;
                self.status = "Loading capabilities…".into();
                self.remote_action = Some(RemoteCreateAction::Capabilities {
                    generation: self.sequence,
                    node: self.remote.clone().unwrap(),
                });
            }
            Step::Directory if !self.reading && !self.path.is_empty() => {
                self.load_agents();
            }
            Step::Worktree
                if absolute_path(&self.worktree_path) && !self.worktree_path.trim().is_empty() =>
            {
                self.load_agents();
            }
            Step::Agent if !self.reading && self.selected_agent.is_some() => {
                self.step = Step::Confirm;
                self.status.clear();
            }
            Step::Confirm if !self.pending && !self.unknown => {
                let Some(provider) = self
                    .selected_agent
                    .as_ref()
                    .and_then(|v| serde_json::from_value(serde_json::json!(v)).ok())
                else {
                    self.status = "Unsupported Agent".into();
                    return;
                };
                let request = pharos_api::CreateSessionRequest {
                    host_id: if self.local {
                        Some(self.host.clone())
                    } else {
                        None
                    },
                    provider: Some(provider),
                    target: Some(if let Some(repo) = &self.worktree_repo {
                        pharos_api::NewSessionTarget::Worktree {
                            repo: repo.clone(),
                            path: self.worktree_path.clone(),
                            base_branch: None,
                            branch_name: if self.worktree_branch.trim().is_empty() {
                                None
                            } else {
                                Some(self.worktree_branch.trim().into())
                            },
                        }
                    } else {
                        pharos_api::NewSessionTarget::Directory {
                            path: self.path.clone(),
                        }
                    }),
                    ..Default::default()
                };
                self.sequence = self.sequence.wrapping_add(1);
                let sent = if let Some(node) = self.remote.clone() {
                    self.remote_action = Some(RemoteCreateAction::Create {
                        generation: self.sequence,
                        node,
                        request,
                    });
                    true
                } else {
                    self.tx
                        .try_send(Command::Create(self.sequence, request))
                        .is_ok()
                };
                if sent {
                    self.pending = true;
                    self.pending_node = self.remote.clone();
                    self.step = Step::Waiting;
                    self.status = "Creating…".into()
                } else {
                    self.status = "Busy · retry".into()
                }
            }
            _ => {}
        }
    }
    fn load_agents(&mut self) {
        self.step = Step::Agent;
        self.selected_agent = None;
        if self.remote.is_some() {
            self.agents = self.remote_agents.clone();
            self.status = if self.agents.is_empty() {
                "No enabled Agents observed".into()
            } else {
                String::new()
            };
        } else {
            self.status = "Loading agents…".into();
            self.sequence = self.sequence.wrapping_add(1);
            self.enqueue(Command::Agents(self.sequence, self.host.clone()));
        }
    }
    pub(crate) fn take_choose_machine(&mut self) -> bool {
        std::mem::take(&mut self.choose_machine)
    }
    pub(crate) fn invalidate(&mut self) {
        if !self.pending {
            self.sequence = self.sequence.wrapping_add(1);
            self.remote_action = None;
            self.reading = false;
        }
    }
    pub(crate) fn take_remote(&mut self) -> Option<RemoteCreateAction> {
        self.remote_action.take()
    }
    pub(crate) fn remote_reply(
        &mut self,
        action: RemoteCreateAction,
        result: Result<Value, String>,
    ) {
        let reply = match action {
            RemoteCreateAction::Capabilities { generation, .. } => {
                Reply::Capabilities(generation, result)
            }
            RemoteCreateAction::Browse { generation, .. } => Reply::Browse(generation, result),
            RemoteCreateAction::Create { generation, .. } => Reply::Create(generation, result),
        };
        self.apply_reply(reply);
    }
    pub fn poll(&mut self) -> Option<(String, Option<String>)> {
        while let Ok(reply) = self.rx.try_recv() {
            self.apply_reply(reply);
        }
        self.completed.take()
    }
    fn apply_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Browse(g, Ok(v)) if g == self.sequence => {
                self.reading = false;
                let Some(path) = v["path"].as_str().filter(|s| !s.is_empty()) else {
                    self.status = "Invalid directory response".into();
                    return;
                };
                self.path = path.into();
                self.parent = v["crumbs"]
                    .as_array()
                    .and_then(|crumbs| {
                        crumbs
                            .iter()
                            .rev()
                            .filter_map(|v| v["path"].as_str())
                            .find(|p| *p != path)
                    })
                    .map(str::to_owned);
                self.list_offset = 0;
                self.entries = v["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["kind"].as_str().is_none_or(|kind| kind == "dir"))
                    .filter_map(|v| Some((v["name"].as_str()?.into(), v["path"].as_str()?.into())))
                    .collect();
                self.status.clear();
            }
            Reply::Capabilities(g, Ok(v)) if g == self.sequence => {
                self.reading = false;
                let policy = &v["policySummary"];
                let caps = policy["enabledCapabilities"].as_array();
                let permitted = caps.is_some_and(|c| {
                    c.iter().any(|v| v == "fs.browse") && c.iter().any(|v| v == "session.create")
                });
                self.remote_agents = policy["enabledAgents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| {
                        let name = v.as_str()?;
                        let _: pharos_api::AdapterKind =
                            serde_json::from_value(serde_json::json!(name)).ok()?;
                        Some((name.into(), "auth unknown".into()))
                    })
                    .collect();
                self.roots = policy["authorizedRoots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                let root = self.roots.first().cloned();
                if v["online"] != true || !permitted {
                    self.status = "Server Node unavailable or capability disabled".into();
                } else if let Some(root) = root {
                    self.step = Step::Directory;
                    self.browse(Some(root));
                } else {
                    self.status = "No authorized directory".into();
                }
            }
            Reply::Capabilities(g, Err(_)) if g == self.sequence => {
                self.reading = false;
                self.status = "Capabilities unavailable".into();
            }
            Reply::Worktrees(g, Ok(v)) if g == self.sequence => {
                self.reading = false;
                if v["worktrees"].is_array() {
                    self.worktree_repo = Some(self.path.clone());
                    self.step = Step::Worktree;
                    self.status = "Enter absolute worktree path".into();
                } else {
                    self.status = "Invalid worktrees response".into();
                }
            }
            Reply::Worktrees(g, Err(_)) if g == self.sequence => {
                self.reading = false;
                self.status = "Not an accessible Git repository".into()
            }
            Reply::Agents(g, Ok(v)) if g == self.sequence => {
                self.reading = false;
                self.agents = v["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|a| a["installed"] == true)
                    .filter_map(|a| {
                        let provider = a["provider"].as_str()?;
                        let _: pharos_api::AdapterKind =
                            serde_json::from_value(serde_json::json!(provider)).ok()?;
                        let auth = if a["loggedIn"] == true {
                            "signed in"
                        } else {
                            "auth unknown"
                        };
                        Some((provider.into(), auth.into()))
                    })
                    .collect();
                self.status = if self.agents.is_empty() {
                    "No installed Agents observed".into()
                } else {
                    String::new()
                };
            }
            Reply::Browse(g, Err(_)) if g == self.sequence => {
                self.reading = false;
                self.path.clear();
                self.status = "Directory unavailable".into()
            }
            Reply::Agents(g, Err(_)) if g == self.sequence => {
                self.reading = false;
                self.status = "Agent discovery unavailable".into()
            }
            Reply::Create(g, result) if g == self.sequence => {
                self.pending = false;
                match result {
                    Ok(v) => {
                        if let Some(id) = v["sessionId"].as_str().filter(|s| !s.is_empty()) {
                            self.visible = false;
                            self.status.clear();
                            self.completed = Some((id.into(), self.pending_node.take()));
                        } else {
                            self.unknown = true;
                            self.step = Step::Unknown;
                            self.status = "Creation outcome unknown · inspect Sessions".into()
                        }
                    }
                    Err(_) => {
                        self.unknown = true;
                        self.step = Step::Unknown;
                        self.status = "Creation outcome unknown · inspect Sessions".into()
                    }
                }
            }
            _ => {}
        }
    }
    pub fn handle(&mut self, event: &Event) {
        if !self.visible {
            return;
        }
        if let Event::Key(k) = event {
            if k.kind != KeyEventKind::Press {
                return;
            }
            if self.step == Step::Worktree {
                let field = if self.edit_branch {
                    &mut self.worktree_branch
                } else {
                    &mut self.worktree_path
                };
                match k.code {
                    KeyCode::Esc => self.visible = false,
                    KeyCode::Tab => self.edit_branch = !self.edit_branch,
                    KeyCode::Enter => self.next(),
                    KeyCode::Backspace => {
                        field.pop();
                    }
                    KeyCode::Char(c)
                        if !c.is_control()
                            && !k.modifiers.intersects(
                                crossterm::event::KeyModifiers::CONTROL
                                    | crossterm::event::KeyModifiers::ALT,
                            )
                            && field.len() < 4096 =>
                    {
                        field.push(c)
                    }
                    _ => {}
                };
                return;
            }
            match k.code {
                KeyCode::Esc => self.visible = false,
                KeyCode::Char('m') if self.step == Step::Machine => {
                    self.choose_machine = true;
                    self.visible = false;
                }
                KeyCode::Char('w') if self.step == Step::Directory => self.worktree(),
                KeyCode::Backspace if self.step == Step::Directory => {
                    if let Some(parent) = self.parent.clone() {
                        self.browse(Some(parent))
                    }
                }
                KeyCode::Down if self.step == Step::Directory || self.step == Step::Agent => {
                    self.list_offset = self
                        .list_offset
                        .saturating_add(1)
                        .min(self.item_count().saturating_sub(1))
                }
                KeyCode::Up if self.step == Step::Directory || self.step == Step::Agent => {
                    self.list_offset = self.list_offset.saturating_sub(1)
                }
                KeyCode::Enter => self.next(),
                KeyCode::Char(c @ '1'..='9') => self.choose(self.list_offset + (c as u8 - b'1') as usize),
                _ => {}
            }
            return;
        }
        if let Event::Mouse(m) = event {
            let p = Position::new(m.column, m.row);
            if self.list.contains(p) && m.kind == MouseEventKind::ScrollDown {
                self.list_offset = self
                    .list_offset
                    .saturating_add(1)
                    .min(self.item_count().saturating_sub(1));
                return;
            }
            if self.list.contains(p) && m.kind == MouseEventKind::ScrollUp {
                self.list_offset = self.list_offset.saturating_sub(1);
                return;
            }
            if m.kind != MouseEventKind::Down(MouseButton::Left) {
                return;
            }
            if self.step == Step::Directory && self.reading && !self.buttons[2].contains(p) { return; }
            if self.step == Step::Machine && self.machine_control.contains(p) {
                self.choose_machine = true;
                self.visible = false;
            } else if self.step == Step::Directory
                && self.roots_control.contains(p)
                && self.remote.is_some()
            {
                self.root_picker = !self.root_picker;
                self.list_offset = 0;
            } else if self.step == Step::Directory && self.parent_control.contains(p) {
                if let Some(parent) = self.parent.clone() {
                    self.browse(Some(parent))
                }
            } else if self.step == Step::Directory && self.worktree_control.contains(p) {
                self.worktree();
            } else if self.step == Step::Worktree && self.worktree_fields[0].contains(p) {
                self.edit_branch = false;
            } else if self.step == Step::Worktree && self.worktree_fields[1].contains(p) {
                self.edit_branch = true;
            } else if self.buttons[2].contains(p) {
                self.visible = false
            } else if self.buttons[1].contains(p) {
                self.next()
            } else if self.list.contains(p) {
                let index = self.list_offset + usize::from(m.row.saturating_sub(self.list.y));
                self.choose(index)
            }
        }
    }
    fn item_count(&self) -> usize {
        match self.step {
            Step::Directory if self.root_picker => self.roots.len(),
            Step::Directory => self.entries.len(),
            Step::Agent => self.agents.len(),
            _ => 0,
        }
    }
    fn worktree(&mut self) {
        if self.path.is_empty() || self.reading {
            return;
        }
        if self.remote.is_some() {
            self.worktree_repo = Some(self.path.clone());
            self.step = Step::Worktree;
            self.status = "Node will validate repository".into();
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.status = "Checking Git repository…".into();
        self.enqueue(Command::Worktrees(
            self.sequence,
            self.host.clone(),
            self.path.clone(),
        ));
    }
    fn choose(&mut self, index: usize) {
        if self.reading { return; }
        match self.step {
            Step::Directory if self.root_picker => {
                if let Some(path) = self.roots.get(index).cloned() {
                    self.root_picker = false;
                    self.browse(Some(path));
                }
            }
            Step::Directory => {
                if let Some((_, path)) = self.entries.get(index) {
                    self.browse(Some(path.clone()))
                }
            }
            Step::Agent => {
                if let Some((agent, _)) = self.agents.get(index) {
                    self.selected_agent = Some(agent.clone())
                }
            }
            _ => {}
        }
    }
    pub fn draw(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        if !self.visible {
            return;
        }
        let width = area.width.min(72);
        let height = area.height.min(18);
        let box_ = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, box_);
        let inner = box_.inner(ratatui::layout::Margin::new(1, 1));
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title("Create Session"),
            box_,
        );
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let stage = match self.step {
            Step::Machine => "Machine",
            Step::Directory => "Directory",
            Step::Worktree => "Create worktree",
            Step::Agent => "Agent",
            Step::Confirm => "Confirm",
            Step::Waiting => "Creating",
            Step::Unknown => "Outcome unknown",
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{} · {}",
                stage,
                super::single_line(&self.machine_label)
            )),
            rows[0],
        );
        self.machine_control = Rect::new(
            rows[0].right().saturating_sub(12),
            rows[0].y,
            rows[0].width.min(12),
            1,
        );
        if self.step == Step::Machine {
            frame.render_widget(Paragraph::new("[Machine]"), self.machine_control);
        }
        frame.render_widget(Paragraph::new(super::single_line(&self.path)), rows[1]);
        self.list = rows[2];
        let shortcut = |i: usize| {
            let n = i.saturating_sub(self.list_offset) + 1;
            if n <= 9 { format!("{n} ") } else { "  ".to_string() }
        };
        let entries: Vec<String> = match self.step {
            Step::Directory if self.root_picker => self
                .roots
                .iter()
                .enumerate()
                .map(|(i, path)| format!("{}{}", shortcut(i), super::single_line(path)))
                .collect(),
            Step::Directory => self
                .entries
                .iter()
                .enumerate()
                .map(|(i, (n, _))| format!("{}{}", shortcut(i), super::single_line(n)))
                .collect(),
            Step::Agent => self
                .agents
                .iter()
                .enumerate()
                .map(|(i, (name, auth))| {
                    format!(
                        "{}{} · {}{}",
                        shortcut(i),
                        super::single_line(name),
                        auth,
                        if self.selected_agent.as_ref() == Some(name) {
                            " ✓"
                        } else {
                            ""
                        }
                    )
                })
                .collect(),
            Step::Confirm => {
                let mut lines = vec![format!("{} · {}", super::single_line(&self.path), self.selected_agent.as_deref().unwrap_or("—"))];
                if !self.worktree_path.is_empty() { lines.push(format!("Worktree: {}", super::single_line(&self.worktree_path))); }
                lines
            },
            _ => vec![],
        };
        frame.render_widget(
            List::new(
                entries
                    .into_iter()
                    .skip(self.list_offset)
                    .map(ListItem::new)
                    .collect::<Vec<_>>(),
            ),
            self.list,
        );
        if self.step == Step::Worktree {
            let fields = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(self.list);
            self.worktree_fields = [fields[0], fields[1]];
            frame.render_widget(
                Paragraph::new(format!("Path: {}", super::single_line(&self.worktree_path))),
                fields[0],
            );
            frame.render_widget(
                Paragraph::new(format!(
                    "Branch: {}",
                    super::single_line(&self.worktree_branch)
                )),
                fields[1],
            );
        }
        self.parent_control = Rect::default();
        self.roots_control = Rect::default();
        self.worktree_control = Rect::default();
        if self.step == Step::Directory && self.status.is_empty() && !self.reading {
            let controls = Layout::horizontal([Constraint::Length(10), Constraint::Length(10), Constraint::Length(12), Constraint::Min(0)]).split(rows[3]);
            self.parent_control = controls[0];
            self.roots_control = controls[1];
            self.worktree_control = controls[2];
            frame.render_widget(Paragraph::new("[Parent]"), controls[0]);
            if self.remote.is_some() { frame.render_widget(Paragraph::new("[Roots]"), controls[1]); }
            frame.render_widget(Paragraph::new("[Worktree]"), controls[2]);
        } else {
            frame.render_widget(Paragraph::new(self.status.as_str()), rows[3]);
        }
        let buttons = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(16),
            Constraint::Length(12),
            Constraint::Min(0),
        ])
        .split(rows[4]);
        self.buttons = [buttons[0], buttons[1], buttons[2]];
        let next = if self.step == Step::Confirm {
            "[Create]"
        } else {
            "[Next]"
        };
        frame.render_widget(Paragraph::new(next), buttons[1]);
        frame.render_widget(Paragraph::new("[Close]"), buttons[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_creation_uses_capabilities_and_never_uses_local_host_or_auto_retries() {
        let mut ui = SessionCreate::new();
        ui.open(None, "Server".into(), false, Some("remote-a".into()));
        ui.next();
        let capability = ui.take_remote().unwrap();
        ui.remote_reply(capability, Ok(serde_json::json!({"online":true,"policySummary":{"authorizedRoots":["/work"],"enabledCapabilities":["fs.browse","session.create"],"enabledAgents":["codex"]}})));
        let browse = ui.take_remote().unwrap();
        ui.remote_reply(browse, Ok(serde_json::json!({"path":"/work","entries":[]})));
        ui.next();
        assert_eq!(ui.agents[0].1, "auth unknown");
        ui.choose(0);
        ui.next();
        ui.next();
        let action = ui.take_remote().unwrap();
        match &action {
            RemoteCreateAction::Create { node, request, .. } => {
                assert_eq!(node, "remote-a");
                assert!(request.host_id.is_none());
            }
            _ => panic!("unexpected action"),
        }
        ui.remote_reply(action, Err("unknown".into()));
        assert!(ui.unknown);
        ui.next();
        assert!(ui.take_remote().is_none());
        assert!(absolute_path("C:\\work\\new"));
    }
    #[test]
    fn creates_worktree_once_and_preserves_unknown_outcome() {
        let mut ui = SessionCreate::new();
        let (tx, requests) = mpsc::sync_channel(2);
        ui.tx = tx;
        let (replies, rx) = mpsc::channel();
        ui.rx = rx;
        ui.open(Some("local".into()), "Local".into(), true, None);
        ui.path = "/repo".into();
        ui.worktree_repo = Some("/repo".into());
        ui.worktree_path = "/repo-new".into();
        ui.selected_agent = Some("codex".into());
        ui.step = Step::Confirm;
        ui.next();
        assert!(ui.pending);
        ui.next();
        let (g, request) = match requests.try_recv().unwrap() {
            Command::Create(g, r) => (g, r),
            _ => panic!("unexpected command"),
        };
        assert!(requests.try_recv().is_err());
        assert!(
            matches!(request.target,Some(pharos_api::NewSessionTarget::Worktree{ref repo,ref path,..}) if repo=="/repo" && path=="/repo-new")
        );
        replies
            .send(Reply::Create(g, Err("transport".into())))
            .unwrap();
        ui.poll();
        assert!(ui.unknown);
        ui.visible = false;
        ui.open(Some("local".into()), "Local".into(), true, None);
        ui.next();
        assert!(requests.try_recv().is_err());
    }
    #[test]
    fn stale_agent_reply_is_ignored_and_unknown_auth_is_visible() {
        let mut ui = SessionCreate::new();
        let (replies, rx) = mpsc::channel();
        ui.rx = rx;
        ui.sequence = 3;
        replies.send(Reply::Agents(2,Ok(serde_json::json!({"agents":[{"provider":"codex","installed":true,"loggedIn":true}]})))).unwrap();
        ui.poll();
        assert!(ui.agents.is_empty());
        replies
            .send(Reply::Agents(
                3,
                Ok(serde_json::json!({"agents":[{"provider":"codex","installed":true}]})),
            ))
            .unwrap();
        ui.poll();
        assert_eq!(ui.agents[0].1, "auth unknown");
    }
    #[test]
    fn mouse_next_requires_local_machine_and_keyboard_matches() {
        let mut ui = SessionCreate::new();
        let (tx, requests) = mpsc::sync_channel(2);
        ui.tx = tx;
        ui.open(Some("local".into()), "Local".into(), true, None);
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| ui.draw(f, f.area())).unwrap();
        let r = ui.buttons[1];
        ui.handle(&Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: r.x,
            row: r.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }));
        assert!(matches!(
            requests.try_recv(),
            Ok(Command::Browse(_, _, None))
        ));
        ui.open(None, "LAN".into(), false, None);
        ui.handle(&Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )));
        assert!(requests.try_recv().is_err());
    }
    #[test]
    fn directory_status_is_rendered_and_loading_blocks_stale_mouse() {
        let mut ui = SessionCreate::new();
        ui.open(Some("local".into()), "Local".into(), true, None);
        ui.step = Step::Directory;
        ui.status = "Directory unavailable".into();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| ui.draw(f, f.area())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Directory unavailable"));
        ui.reading = true;
        ui.entries = vec![("stale".into(), "/stale".into())];
        ui.parent_control = Rect::new(1, 1, 1, 1);
        let before = ui.sequence;
        ui.handle(&Event::Mouse(crossterm::event::MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 1, row: 1, modifiers: crossterm::event::KeyModifiers::NONE }));
        assert_eq!(ui.sequence, before);
    }
    #[test]
    fn keyboard_selects_visible_scrolled_item() {
        let mut ui = SessionCreate::new();
        ui.visible = true;
        ui.step = Step::Agent;
        ui.agents = (0..12).map(|i| (format!("agent{i}"), "unknown".into())).collect();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| ui.draw(f, f.area())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("9 agent8"));
        assert!(text.contains("  agent9"));
        assert!(!text.contains("10 agent9"));
        ui.list_offset = 10;
        terminal.draw(|f| ui.draw(f, f.area())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("1 agent10"));
        ui.handle(&Event::Key(crossterm::event::KeyEvent::new(KeyCode::Char('1'), crossterm::event::KeyModifiers::NONE)));
        assert_eq!(ui.selected_agent.as_deref(), Some("agent10"));
    }

}
