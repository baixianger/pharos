//! Foreground terminal client for the hosted collaboration APIs.
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::{
    io::{self, IsTerminal, stdout},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Duration,
};
use url::Url;

fn cloud_input_panel(title: &str) -> Block<'_> {
    crate::tui_style::input_panel(title)
        .borders(ratatui::widgets::Borders::NONE)
        .padding(ratatui::widgets::Padding::new(1, 1, 0, 1))
}

fn cloud_composer_inner(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    let mut inner = cloud_input_panel("Message").inner(area);
    inner.height = inner.height.min(area.height.saturating_sub(2));
    inner
}
fn cloud_composer_click(
    text: &str,
    cursor: &mut crate::tui_input::EditorCursor,
    area: ratatui::layout::Rect,
    pos: ratatui::layout::Position,
) -> bool {
    let inner = cloud_composer_inner(area);
    if !inner.contains(pos) {
        return false;
    }
    let layout = crate::tui_input::layout(text, usize::from(inner.width), cursor);
    let byte = layout.byte_at(
        usize::from(pos.x - inner.x),
        usize::from(pos.y - inner.y),
        layout.visible_start(usize::from(inner.height)),
    );
    cursor.set_byte(text, byte);
    true
}
fn end_goes_to_latest(modifiers: KeyModifiers, directory: bool) -> bool {
    modifiers.contains(KeyModifiers::CONTROL) || directory
}
fn details_consumes(event: &Event, details_open: &mut bool) -> bool {
    if !*details_open {
        return false;
    }
    if matches!(event, Event::Key(k) if k.kind == KeyEventKind::Press && matches!(k.code, KeyCode::Esc | KeyCode::F(9)))
    {
        *details_open = false;
    }
    true
}
fn navigation_tab(event: &Event) -> Option<usize> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press {
        return None;
    }
    match (key.code, key.modifiers) {
        (KeyCode::F(number @ 1..=4), KeyModifiers::NONE) => Some(usize::from(number - 1)),
        (KeyCode::Char(number @ '1'..='4'), KeyModifiers::ALT) => {
            Some(number as usize - '1' as usize)
        }
        _ => None,
    }
}

fn help_lines(tab: usize) -> Vec<&'static str> {
    let mut lines = vec![
        "F1–F4 / Alt 1–4  Switch tab   F5  Settings",
        "F6 / ?  Help   F7  Mouse   F8  Expand   F9  Details",
        "Ctrl-C  Exit",
        "",
    ];
    if tab < 2 {
        lines.extend([
            "Tab  List / message focus",
            "↑ ↓  Select context   Enter  Open / send",
            "Alt-Enter  New line",
            "Ctrl-R  Refresh   Ctrl-O  Older history",
            "Page Up / Down  Scroll",
            "Ctrl-P  Permissions   Ctrl-G  Receipt",
            "Ctrl-D twice  Cancel Super Agent run",
            "Ctrl-X twice  Clear checked uncertain send",
            "? opens help in list focus; drafts keep ?",
        ]);
    } else {
        lines.extend([
            "n  Machines   g  Collapse / expand all",
            "↑ ↓  Select   Enter  Open / collapse project",
            "Ctrl-N  Create Session   r / Ctrl-R  Refresh",
            "a  All Sessions   s / o  Sessions / Overview",
            "Tab  List / message or Machine details",
            "Enter  Send live local Session message",
            "Alt-Enter  New line   Esc  Leave message",
            "Ctrl-O / scroll at top  Older local history",
            "Ctrl-B  Queue details   Ctrl-G  Receipt",
            "Ctrl-X twice  Forget checked pending send",
            "Home / End  Machine list start / end",
            "m  Next remote page   Page Up / Down  Scroll",
        ]);
    }
    lines.extend(["", "Esc / F6  Close"]);
    lines
}
fn draw_help(frame: &mut ratatui::Frame<'_>, tab: usize, scroll: u16) {
    let area = frame.area();
    let width = area.width.min(60);
    let height = area.height.min(20);
    let popup = ratatui::layout::Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(ratatui::widgets::Clear, popup);
    frame.render_widget(Paragraph::new("").style(crate::tui_style::base()), popup);
    frame.render_widget(
        Paragraph::new(help_lines(tab).join("\n"))
            .scroll((scroll, 0))
            .block(crate::tui_style::dialog("Keyboard shortcuts")),
        popup,
    );
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum LoginTarget {
    CloudTab(usize),
    MachinePicker(usize),
}
#[derive(Default)]
struct LoginLayout {
    primary: ratatui::layout::Rect,
    cancel: ratatui::layout::Rect,
    workspaces: ratatui::layout::Rect,
}
fn draw_login(
    frame: &mut ratatui::Frame<'_>,
    lines: &[String],
    workspaces: &[String],
    selection: usize,
    state: &mut ListState,
    browser_ready: bool,
    retry: bool,
) -> LoginLayout {
    use ratatui::layout::Rect;
    let area = frame.area();
    let width = area.width.saturating_sub(2).min(72);
    let height = area
        .height
        .saturating_sub(2)
        .min(if workspaces.is_empty() { 10 } else { 15 });
    let modal = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(ratatui::widgets::Clear, modal);
    let block = crate::tui_style::dialog("Sign in required");
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let rows = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    let workspace_rect = if workspaces.is_empty() {
        frame.render_widget(
            Paragraph::new(lines.join("\n")).wrap(Wrap { trim: false }),
            rows[0],
        );
        Rect::default()
    } else {
        state.select(Some(selection));
        let items: Vec<_> = workspaces
            .iter()
            .map(|w| ListItem::new(safe_text(w)))
            .collect();
        let list_block = Block::default().title("Workspace");
        let content = list_block.inner(rows[0]);
        frame.render_stateful_widget(
            List::new(items).highlight_symbol("› ").block(list_block),
            rows[0],
            state,
        );
        content
    };
    let buttons = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(18),
        Constraint::Length(10),
    ])
    .split(rows[1]);
    frame.render_widget(
        Paragraph::new(if browser_ready {
            "[Open browser]"
        } else if retry {
            "[Retry]"
        } else {
            ""
        }),
        buttons[1],
    );
    frame.render_widget(Paragraph::new("[Cancel]"), buttons[2]);
    LoginLayout {
        primary: buttons[1],
        cancel: buttons[2],
        workspaces: workspace_rect,
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum Target {
    Agent(String),
    Channel(String),
    Thread(String, String),
    Node(String),
    Session(String, String),
}
/// Content rows and optional pinned activity row share the title's true inset.
fn cloud_transcript_areas(
    area: ratatui::layout::Rect,
    thinking: bool,
) -> (ratatui::layout::Rect, Option<ratatui::layout::Rect>) {
    let inner = crate::tui_layout::object_title_inner(area);
    let reserved = u16::from(thinking && inner.height > 0);
    let transcript = ratatui::layout::Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(reserved),
    );
    let status = (reserved > 0)
        .then(|| ratatui::layout::Rect::new(inner.x, inner.bottom() - 1, inner.width, 1));
    (transcript, status)
}
#[derive(Clone, Debug)]
struct Entry {
    title: String,
    target: Target,
}
fn cloud_entry_title(entry: &Entry) -> String {
    match entry.target {
        Target::Channel(_) => format!("Channel: {}", safe_text(&entry.title)),
        Target::Thread(_, _) => format!("Thread: {}", safe_text(&entry.title)),
        _ => safe_text(&entry.title),
    }
}
fn cloud_sidebar_label(entry: &Entry) -> String {
    let prefix = match entry.target {
        Target::Thread(_, _) => "↳ ",
        Target::Channel(_) => "# ",
        _ => "",
    };
    format!("{prefix}{}", safe_text(&entry.title))
}
/// Replace one Channel's thread rows without moving the highlighted row.
/// Periodic Channel refresh must not re-point the reader's cursor, and a
/// Channel that disappeared from the directory is left alone instead of
/// panicking on a missing row.
fn splice_threads(
    entries: &mut Vec<Entry>,
    channel: &str,
    threads: Vec<Entry>,
    selected: &mut usize,
) {
    let highlighted = entries.get(*selected).map(|e| e.target.clone());
    entries.retain(|e| !matches!(&e.target, Target::Thread(c, _) if c == channel));
    let Some(pos) = entries
        .iter()
        .position(|e| e.target == Target::Channel(channel.to_owned()))
    else {
        return;
    };
    entries.splice(pos + 1..pos + 1, threads);
    if let Some(target) = highlighted
        && let Some(index) = entries.iter().position(|e| e.target == target)
    {
        *selected = index;
    }
}
fn thread_reply_matches(g: u64, current: u64, channel: &str, active: Option<&Target>) -> bool {
    g == current && matches!(active,Some(Target::Channel(id)) if id==channel)
}
#[derive(Debug, PartialEq, Eq)]
enum AgentSettingsClick {
    Cancel,
    Action(KeyCode),
    Ignore,
}
fn agent_settings_click(
    pos: ratatui::layout::Position,
    modal: ratatui::layout::Rect,
    controls: &[ratatui::layout::Rect; 7],
) -> AgentSettingsClick {
    if !modal.contains(pos) {
        return AgentSettingsClick::Cancel;
    }
    controls
        .iter()
        .position(|rect| rect.contains(pos))
        .and_then(mouse_consent_key)
        .map(AgentSettingsClick::Action)
        .unwrap_or(AgentSettingsClick::Ignore)
}
fn mouse_consent_key(index: usize) -> Option<KeyCode> {
    match index {
        0..=3 => Some(KeyCode::Char((b'1' + index as u8) as char)),
        4 => Some(KeyCode::Char('t')),
        5 => Some(KeyCode::Enter),
        6 => Some(KeyCode::Esc),
        _ => None,
    }
}
fn mouse_send_enabled(
    sending: bool,
    directory: bool,
    consent: bool,
    target: Option<&Target>,
    input: &str,
) -> bool {
    !sending
        && !directory
        && !consent
        && matches!(
            target,
            Some(Target::Agent(_) | Target::Channel(_) | Target::Thread(_, _))
        )
        && !input.trim().is_empty()
}
fn draft_allows_switch(input: &str, actions: &[bool; 4]) -> bool {
    input.is_empty() && !actions.iter().any(|v| *v)
}
fn target_in_tab(target: &Target, tab: usize) -> bool {
    match tab {
        0 => matches!(target, Target::Agent(_)),
        1 => matches!(target, Target::Channel(_) | Target::Thread(_, _)),
        _ => false,
    }
}
struct Client {
    base: Url,
    origin: Url,
    cookie: String,
    principal: String,
    tenant: String,
    agent: ureq::Agent,
    pending: PathBuf,
}
fn read_instance(path: &std::path::Path) -> Option<String> {
    let value = std::fs::read_to_string(path).ok()?.trim().to_owned();
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) { return None }
    Some(value)
}

impl Client {
    /// Stable per-install TUI identifier for record-only client provenance.
    /// Creation is exclusive: concurrent senders agree on the first writer.
    fn client_instance(&self) -> Option<String> {
        let path = self.pending.with_file_name("client-instance");
        if let Some(value) = read_instance(&path) { return Some(value) }
        let value = uuid::Uuid::new_v4().to_string();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                if file.write_all(format!("{value}\n").as_bytes()).is_ok() { read_instance(&path) } else { None }
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_instance(&path),
            Err(_) => None,
        }
    }
    fn get(&self, segments: &[&str], query: Option<&[(&str, &str)]>) -> Result<Value, String> {
        let mut parts = vec!["api", "v1", "tenants", self.tenant.as_str()];
        if self.tenant.is_empty()
            || self.tenant == "."
            || self.tenant == ".."
            || segments
                .iter()
                .any(|s| s.is_empty() || *s == "." || *s == "..")
        {
            return Err("Invalid resource ID".into());
        }
        parts.extend_from_slice(segments);
        let mut url = crate::tenant_commands::endpoint(&self.base, &parts)?;
        if let Some(query) = query {
            url.query_pairs_mut().extend_pairs(query);
        }
        let response = crate::tenant_commands::request(
            &self.agent,
            "GET",
            url,
            &self.origin,
            Some(&self.cookie),
            None,
            None,
        )?;
        response
            .into_json()
            .map_err(|_| "Invalid server response".into())
    }
    fn load_principal(&mut self) -> Result<(), String> {
        let url = crate::tenant_commands::endpoint(&self.base, &["api", "v1", "me"])?;
        let v: Value = crate::tenant_commands::request(
            &self.agent,
            "GET",
            url,
            &self.origin,
            Some(&self.cookie),
            None,
            None,
        )?
        .into_json()
        .map_err(|_| "Invalid identity response")?;
        self.principal = field(&v, "id")?.to_owned();
        Ok(())
    }
    fn send(
        &self,
        target: &Target,
        body: &str,
        consent: Option<Value>,
    ) -> Result<Option<String>, String> {
        self.send_with_model(target, body, consent, None)
    }
    fn send_with_model(
        &self,
        target: &Target,
        body: &str,
        consent: Option<Value>,
        model: Option<String>,
    ) -> Result<Option<String>, String> {
        if body.trim().is_empty() || body.len() > 16384 {
            return Err("Message must contain 1–16384 bytes".into());
        }
        if matches!(target, Target::Node(_) | Target::Session(_, _)) {
            return Err("This view is read-only".into());
        }
        let mut payload = json!({"body":body});
        if let Some(model) = model {
            if !matches!(target, Target::Agent(_)) {
                return Err("Model applies only to Super Agent".into());
            }
            payload["modelSelection"] = json!(model);
        }
        if let Some(value) = consent {
            if !matches!(target, Target::Agent(_)) {
                return Err("Consent applies only to Super Agent".into());
            }
            payload["consent"] = value;
        }
        let serialized = serde_json::to_vec(&payload).map_err(|_| "Invalid message")?;
        if matches!(target, Target::Agent(_)) && serialized.len() > 17000 {
            return Err("Message and permissions exceed the server limit".into());
        }
        let scope = json!({"base":self.base.as_str(),"origin":self.origin.as_str(),"tenant":self.tenant,"principal":self.principal,"target":target,"digest":hex::encode(Sha256::digest(&serialized))});
        let key = reserve_pending(&self.pending, &scope)?;
        let mut parts = vec!["api", "v1", "tenants", self.tenant.as_str()];
        match target {
            Target::Agent(c) => parts.extend(["channels", c, "superagent", "messages"]),
            Target::Channel(c) => parts.extend(["channels", c, "messages"]),
            Target::Thread(_, t) => parts.extend(["threads", t, "messages"]),
            Target::Node(_) | Target::Session(_, _) => return Err("This view is read-only".into()),
        }
        let url = crate::tenant_commands::endpoint(&self.base, &parts)?;
        let mut request = self
            .agent
            .post(url.as_str())
            .set("Origin", &self.origin.origin().ascii_serialization())
            .set("Idempotency-Key", &key)
            .set("X-Pharos-Client", "desktop");
        if let Some(instance) = self.client_instance() {
            request = request.set("X-Pharos-Client-Instance", &instance);
        }
        request = if self.cookie.starts_with("Bearer ") {
            request.set("Authorization", &self.cookie)
        } else {
            request.set("Cookie", &self.cookie)
        };
        let response = match request.send_json(payload) {
            Ok(response) => response,
            Err(ureq::Error::Status(code, response)) => {
                let rejected = response
                    .into_json::<Value>()
                    .ok()
                    .is_some_and(|v| v["error"]["code"] == "notAccepted");
                if rejected {
                    clear_pending(&self.pending, &key)?;
                    return Err(format!("Message not accepted (HTTP {code})"));
                }
                return Err(format!(
                    "Send unconfirmed (HTTP {code}); retry the same message or check receipt"
                ));
            }
            Err(_) => {
                return Err("Send unconfirmed; retry the same message or check receipt".into());
            }
        };
        let value: Value = response
            .into_json()
            .map_err(|_| "Send unconfirmed; retry the same message to check safely")?;
        let confirmed = match target {
            Target::Agent(_) => {
                value["status"] == "accepted"
                    && value["runId"].as_str().is_some_and(|s| !s.is_empty())
            }
            Target::Channel(c) => {
                value["channelId"] == *c && value["id"].as_str().is_some_and(|s| !s.is_empty())
            }
            Target::Node(_) | Target::Session(_, _) => false,
            Target::Thread(_, t) => {
                value["threadId"] == *t && value["id"].as_str().is_some_and(|s| !s.is_empty())
            }
        };
        if !confirmed {
            return Err("Send unconfirmed; retry the same message to check safely".into());
        }
        clear_pending(&self.pending, &key)?;
        Ok(if matches!(target, Target::Agent(_)) {
            value["runId"].as_str().map(str::to_owned)
        } else {
            None
        })
    }
    fn recover(&self) -> Result<String, String> {
        let pending = read_pending(&self.pending)?;
        let scope = &pending["scope"];
        let key = field(&pending, "key")?;
        if scope["base"] != self.base.as_str()
            || scope["origin"] != self.origin.as_str()
            || scope["tenant"] != self.tenant
            || scope["principal"] != self.principal
        {
            return Err("Pending request belongs to another workspace".into());
        }
        let target: Target = serde_json::from_value(scope["target"].clone())
            .map_err(|_| "Invalid pending request")?;
        let result = match &target {
            Target::Agent(c) => self.get(&["channels", c, "superagent", "requests", key], None),
            Target::Channel(c) => self.get(&["channels", c, "messages", "requests", key], None),
            Target::Thread(_, _) => {
                return Err(
                    "Thread send unconfirmed: inspect its messages before resolving manually"
                        .into(),
                );
            }
            _ => return Err("Invalid pending request".into()),
        }?;
        let confirmed = match &target {
            Target::Agent(_) => {
                result["messageId"].as_str().is_some_and(|v| !v.is_empty())
                    && result["runId"].as_str().is_some_and(|v| !v.is_empty())
            }
            Target::Channel(c) => {
                result["channelId"] == *c && result["id"].as_str().is_some_and(|v| !v.is_empty())
            }
            _ => false,
        };
        if !confirmed {
            return Err("Request receipt could not be confirmed".into());
        }
        clear_pending(&self.pending, key)?;
        Ok("Previous message confirmed".into())
    }
    fn pending_description(&self) -> Result<String, String> {
        let pending = read_pending(&self.pending)?;
        let scope = &pending["scope"];
        if scope["base"] != self.base.as_str()
            || scope["origin"] != self.origin.as_str()
            || scope["tenant"] != self.tenant
            || scope["principal"] != self.principal
        {
            return Err("Pending request belongs to another account or workspace".into());
        }
        let target: Target = serde_json::from_value(scope["target"].clone())
            .map_err(|_| "Invalid pending request")?;
        Ok(format!(
            "Account {} · target {:?} · delivery unknown. Inspect the conversation; Ctrl-X again clears the pending record.",
            self.principal, target
        ))
    }
    fn forget_pending_after_inspection(&self) -> Result<String, String> {
        let pending = read_pending(&self.pending)?;
        let scope = &pending["scope"];
        if scope["base"] != self.base.as_str()
            || scope["origin"] != self.origin.as_str()
            || scope["tenant"] != self.tenant
            || scope["principal"] != self.principal
        {
            return Err("Pending request belongs to another workspace".into());
        }
        let target: Target = serde_json::from_value(scope["target"].clone())
            .map_err(|_| "Invalid pending request")?;
        if matches!(target, Target::Node(_) | Target::Session(_, _)) {
            return Err("Invalid pending request".into());
        }
        clear_pending(&self.pending, field(&pending, "key")?)?;
        Ok("Pending send cleared after manual inspection".into())
    }
    fn cancel_run(&self, channel: &str, run: &str) -> Result<String, String> {
        let url = crate::tenant_commands::endpoint(
            &self.base,
            &[
                "api",
                "v1",
                "tenants",
                &self.tenant,
                "channels",
                channel,
                "superagent",
                "runs",
                run,
                "cancel",
            ],
        )?;
        let result = crate::tenant_commands::request(
            &self.agent,
            "POST",
            url,
            &self.origin,
            Some(&self.cookie),
            None,
            None,
        )
        .map_err(|_| "Cancel outcome unknown; refresh run status before deciding what to do")?;
        let v: Value = result
            .into_json()
            .map_err(|_| "Cancel outcome unknown; refresh run status")?;
        if v["runId"] != run {
            return Err("Cancel outcome unknown; refresh run status".into());
        }
        Ok(format!("Run: {}", safe_text(field(&v, "status")?)))
    }
    fn directory(&self) -> Result<Vec<Entry>, String> {
        let mut entries = Vec::new();
        // Self-hosted Servers without a worker do not mount this optional route.
        // Only its explicit 404 means unavailable; auth, transport and parse errors
        // must still fail rather than presenting a misleading empty directory.
        let agents = match self.get(&["superagents"], None) {
            Ok(value) => value,
            Err(error) if error == "HTTP 404" => json!({"superagents": []}),
            Err(error) => return Err(error),
        };
        let channels = self.get(&["channels"], None)?;
        for a in agents["superagents"]
            .as_array()
            .ok_or("Invalid Super Agent list")?
        {
            let c = field(a, "channelId")?;
            entries.push(Entry {
                title: a["displayName"]
                    .as_str()
                    .or_else(|| a["name"].as_str())
                    .filter(|name| {
                        !name.trim().is_empty()
                            && *name != c
                            && Some(*name) != a["agentId"].as_str()
                    })
                    .map(safe_text)
                    .unwrap_or_else(|| "Super Agent".into()),
                target: Target::Agent(c.to_owned()),
            });
        }
        for c in channels["channels"]
            .as_array()
            .ok_or("Invalid Channel list")?
        {
            let id = field(c, "id")?;
            entries.push(Entry {
                title: c["name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty() && *name != id)
                    .map(safe_text)
                    .unwrap_or_else(|| "Channel".into()),
                target: Target::Channel(id.to_owned()),
            });
        }
        let nodes = self.get(&["nodes"], None)?;
        for n in nodes["nodes"].as_array().ok_or("Invalid Node list")? {
            let id = field(n, "nodeId")?;
            entries.push(Entry {
                title: format!(
                    "Node · {} ({})",
                    n["displayName"].as_str().unwrap_or(id),
                    n["presence"].as_str().unwrap_or("unknown")
                ),
                target: Target::Node(id.to_owned()),
            });
        }
        Ok(entries)
    }
    fn inventory(&self, node: &str) -> Result<(Vec<Entry>, Vec<String>), String> {
        let v = self.get(&["nodes", node, "inventory"], None)?;
        let mut entries = Vec::new();
        for session in v["sessions"].as_array().ok_or("Invalid Session list")? {
            if session["archived"] == true {
                continue;
            }
            let id = field(session, "sessionId")?;
            entries.push(Entry {
                title: format!("  ↳ {}", session["title"].as_str().unwrap_or(id)),
                target: Target::Session(node.to_owned(), id.to_owned()),
            });
        }
        let mut status = vec![format!("Sessions: {}", entries.len())];
        if v["nextCursor"].is_string() {
            status.push("More Sessions available on this Node".into());
        }
        if v["inventoryStale"] == true {
            status.push("Inventory is stale".into());
        }
        if v["sourceComplete"] != true {
            status.push("Inventory completeness unknown or incomplete".into());
        }
        Ok((entries, status))
    }
    fn threads(&self, channel: &str) -> Result<Vec<Entry>, String> {
        let value = self.get(&["channels", channel, "threads"], None)?;
        value["threads"]
            .as_array()
            .ok_or("Invalid Thread list")?
            .iter()
            .map(|t| {
                let id = field(t, "id")?;
                if field(t, "channelId")? != channel {
                    return Err("Thread belongs to another Channel".into());
                }
                Ok(Entry {
                    title: t["title"]
                        .as_str()
                        .filter(|title| !title.trim().is_empty() && *title != id)
                        .map(safe_text)
                        .unwrap_or_else(|| "Thread".into()),
                    target: Target::Thread(channel.into(), id.into()),
                })
            })
            .collect()
    }
    fn messages(&self, target: &Target, before: Option<&str>) -> Result<MessagePage, String> {
        let mut query = vec![("window", "latest")];
        if let Some(cursor) = before {
            query.push(("before", cursor));
        }
        let value = match target {
            Target::Agent(c) => {
                self.get(&["channels", c, "superagent", "messages"], Some(&query))?
            }
            Target::Channel(c) => self.get(&["channels", c, "messages"], Some(&query))?,
            Target::Thread(_, t) => self.get(&["threads", t, "messages"], Some(&query))?,
            Target::Node(_) => return Err("Select a Session".into()),
            Target::Session(_, _) => return Err("Select a local Session".into()),
        };
        let messages = value["messages"]
            .as_array()
            .ok_or("Invalid message list")?
            .clone();
        for m in &messages {
            if let Target::Channel(c) = target {
                if field(m, "channelId")? != c {
                    return Err("Channel mismatch".into());
                }
            }
            if let Target::Thread(_, t) = target {
                if field(m, "threadId")? != t {
                    return Err("Thread mismatch".into());
                }
            }
            field(m, "body")?;
        }
        let mut run = None;
        let mut run_status = None;
        let mut status_detail = Vec::new();
        let mut raw_context_detail = None;
        let mut context = crate::tui_context::ContextUsage::default();
        if let Target::Agent(c) = target
            && before.is_none()
        {
            run = messages.iter().rev().find_map(|m| {
                m["runId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            });
            if let Some(id) = &run
                && let Ok(status) = self.get(&["channels", c, "superagent", "runs", id], None)
            {
                run_status = status["status"].as_str().map(safe_text);
                if let Some(reason) = status["blockedReason"].as_str().filter(|v| !v.is_empty()) {
                    status_detail.push(format!("Blocked: {}", safe_text(reason)));
                }
            }
            if let Ok(status) = self.get(&["channels", c, "superagent", "status"], None) {
                context = crate::tui_context::ContextUsage::from_superagent(&status);
                status_detail.extend(context_details(&status));
                raw_context_detail =
                    observed_timestamp(&status).map(|value| format!("Observed: {value}"));
            }
        }
        let previous = match &value["previousCursor"] {
            Value::Null => None,
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            _ => return Err("Invalid message cursor".into()),
        };
        Ok(MessagePage {
            messages,
            previous,
            run,
            run_status,
            status_detail,
            raw_context_detail,
            context,
        })
    }
}
fn reconcile_run_projection(known: Option<&str>, projected: Option<&str>) -> bool {
    known.is_none() || known == projected
}
fn retry_delay(attempt: u8) -> Option<Duration> {
    (attempt < 3).then(|| Duration::from_secs(1 << attempt))
}
fn should_poll_run(status: Option<&str>) -> bool {
    matches!(status, Some("accepted" | "running" | "waiting" | "blocked"))
}
/// Which views get the periodic reload. An Agent keeps following while its run
/// is live; Channel and Thread have no run stream, so they poll on the same
/// bounded tick to pick up messages other authors send.
///
/// Polling is tied to what is actually on screen: the target must belong to the
/// current top-level tab, the cloud page must be signed in, and no modal may
/// cover the conversation. Leaving the page (another tab, Settings, Help,
/// Login, consent, details) pauses the reads; coming back resumes them on the
/// next tick. A reader who scrolled back or loaded older pages is never yanked
/// to the bottom, and the caller's in-flight flag keeps one request at a time.
fn should_auto_refresh(
    target: Option<&Target>,
    tab: usize,
    cloud_ready: bool,
    overlay_open: bool,
    scroll_back: usize,
    history_extended: bool,
    run_status: Option<&str>,
) -> bool {
    if !cloud_ready || overlay_open || scroll_back > 0 || history_extended {
        return false;
    }
    let Some(target) = target else {
        return false;
    };
    if !target_in_tab(target, tab) {
        return false;
    }
    match target {
        Target::Agent(_) => should_poll_run(run_status),
        Target::Channel(_) | Target::Thread(..) => true,
        _ => false,
    }
}
/// Reaching the bottom of an older-page window restores live follow, so the
/// view cannot stay frozen with no visible way back. The older pages stay one
/// Ctrl-O away.
fn dedup_message_ids(messages: &mut Vec<Value>) {
    let mut ids = std::collections::HashSet::new();
    messages.reverse();
    messages.retain(|message| {
        message
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .is_none_or(|id| ids.insert(id.to_owned()))
    });
    messages.reverse();
}
fn transcript_scroll(total: usize, height: usize, back: usize) -> usize {
    total.saturating_sub(height).saturating_sub(back)
}
fn returns_to_latest(scroll_back: usize, history_extended: bool) -> bool {
    history_extended && scroll_back == 0
}
fn observed_timestamp(status: &Value) -> Option<String> {
    status["lastUsage"]["observedAtMs"]
        .as_i64()
        .and_then(|ms| {
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
        })
        .and_then(|dt| {
            dt.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
}
fn context_details(status: &Value) -> Vec<String> {
    let observed = observed_timestamp(status);
    let compaction = status["compactionState"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(safe_text)
        .unwrap_or_else(|| "—".into());
    vec![
        format!(
            "Observed: {}",
            crate::tui_status::relative_time(observed.as_deref())
        ),
        format!("Compaction: {compaction}"),
    ]
}
// Save only an opaque request key and a hash before the first network write. Repeating
// the same text reuses the original key; different text is fenced until resolved.
fn read_pending(path: &std::path::Path) -> Result<Value, String> {
    let mut data = Vec::new();
    pharos_platform::open_private_file(path)
        .map_err(|_| "No readable pending send")?
        .take(16385)
        .read_to_end(&mut data)
        .map_err(|_| "Cannot read pending send")?;
    if data.len() > 16384 {
        return Err("Invalid pending send".into());
    }
    serde_json::from_slice(&data).map_err(|_| "Invalid pending send".into())
}
fn clear_pending(path: &std::path::Path, key: &str) -> Result<(), String> {
    if field(&read_pending(path)?, "key")? != key {
        return Err("Pending request changed".into());
    }
    std::fs::remove_file(path).map_err(|_| "Cannot remove pending receipt")?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or("Invalid pending path")?)
        .and_then(|d| d.sync_all())
        .map_err(|_| "Cannot sync pending receipt")?;
    Ok(())
}
fn reserve_pending(path: &std::path::Path, scope: &Value) -> Result<String, String> {
    let load = || -> Result<String, String> {
        let pending = read_pending(path)?;
        if pending["scope"] != *scope {
            return Err("Previous send is unconfirmed; use Ctrl-G to check it".into());
        }
        Ok(field(&pending, "key")?.to_owned())
    };
    let key = uuid::Uuid::new_v4().to_string();
    let bytes = serde_json::to_vec(&json!({"scope":scope,"key":key}))
        .map_err(|_| "Cannot save pending send")?;

    match pharos_platform::create_private_file(path) {
        Ok(mut f) => {
            f.write_all(&bytes)
                .and_then(|_| f.sync_all())
                .map_err(|_| "Cannot save pending send")?;
            #[cfg(unix)]
            std::fs::File::open(path.parent().ok_or("Invalid pending path")?)
                .and_then(|d| d.sync_all())
                .map_err(|_| "Cannot sync pending send")?;
            Ok(key)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => load(),
        Err(_) => Err("Cannot save pending send".into()),
    }
}
const MAX_DRAFT_BYTES: usize = 16384;
fn append_draft(draft: &mut String, text: &str) -> Result<(), &'static str> {
    let normalized = text.replace("\r\n", "\n");
    if normalized
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("Paste contains unsupported control characters");
    }
    if draft
        .len()
        .checked_add(normalized.len())
        .is_none_or(|n| n > MAX_DRAFT_BYTES)
    {
        return Err("Message exceeds 16384 bytes");
    }
    draft.push_str(&normalized);
    Ok(())
}
fn is_newline_key(key: &crossterm::event::KeyEvent) -> bool {
    key.code == KeyCode::Enter
        && key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT)
}
fn apply_paste(
    draft: &mut String,
    text: &str,
    editable: bool,
    cancel: &mut bool,
    forget: &mut bool,
) -> Result<(), &'static str> {
    *cancel = false;
    *forget = false;
    if editable {
        append_draft(draft, text)?;
    }
    Ok(())
}
fn record_cloud_error(
    lines: &mut Vec<String>,
    detail: &mut Option<String>,
    error: String,
    uncertain_write: bool,
) {
    use crate::tui_status::{ErrorKind, error_title, http_error};
    let kind = if uncertain_write {
        ErrorKind::OutcomeUnknown
    } else if let Some(status) = error
        .strip_prefix("HTTP ")
        .and_then(|v| v.parse::<u16>().ok())
    {
        http_error(status, false)
    } else if error.contains("transport") {
        ErrorKind::Offline
    } else if error.starts_with("Invalid ") {
        ErrorKind::InvalidResponse
    } else {
        ErrorKind::Other
    };
    *detail = Some(safe_text(&error).chars().take(2000).collect());
    *lines = vec![format!("{} · F9 Details", error_title(kind))];
}
/// A failed refresh keeps the messages already on screen unless the failure
/// means the caller may no longer see them (401/403/404) or nothing was loaded.
fn keeps_messages_on_history_error(has_messages: bool, error: &str) -> bool {
    has_messages && !crate::tui_local_view::history_error_clears_content(error)
}
/// Drop everything a revoked or deleted Session may still be showing: text,
/// context details, run state, cursor and live-follow state. Ordinary
/// transport failures never call this; they keep the transcript.
#[allow(clippy::too_many_arguments)]
fn clear_cloud_history_state(
    messages: &mut Option<Vec<Value>>,
    context: &mut crate::tui_context::ContextUsage,
    run_status: &mut Option<String>,
    status_detail: &mut Vec<String>,
    raw_context_detail: &mut Option<String>,
    last_run: &mut Option<String>,
    previous: &mut Option<String>,
    history_extended: &mut bool,
    scroll_back: &mut usize,
    partial: &mut Option<(u64, String)>,
    live_target: &mut Option<crate::tui_stream::StreamTarget>,
    attempted_stream: &mut Option<crate::tui_stream::StreamTarget>,
) {
    *messages = None;
    *context = crate::tui_context::ContextUsage::default();
    *run_status = None;
    status_detail.clear();
    *raw_context_detail = None;
    *last_run = None;
    *previous = None;
    *history_extended = false;
    *scroll_back = 0;
    *partial = None;
    *live_target = None;
    *attempted_stream = None;
}
/// One short, deduplicated status line instead of a growing pile of retries.
fn push_cloud_notice(lines: &mut Vec<String>, notice: &str) {
    if lines.last().map(String::as_str) != Some(notice) {
        lines.push(notice.to_owned());
    }
}
fn safe_text(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}
fn provider_images_enabled() -> bool {
    use std::io::IsTerminal;
    image_policy(
        std::io::stdout().is_terminal(),
        std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        std::env::var("TERM").ok().as_deref(),
    )
}
fn image_policy(tty: bool, no_color: bool, term: Option<&str>) -> bool {
    tty && !no_color && term.is_some_and(|v| !v.is_empty() && v != "dumb")
}
fn draw_provider_images(
    frame: &mut ratatui::Frame<'_>,
    images: &mut crate::tui_images::TerminalImages,
    slots: Vec<(String, ratatui::layout::Rect, String)>,
) {
    for (name, area, placement) in slots {
        if let Some(provider) = crate::tui_images::Provider::from_name(&name) {
            if !images.provider(frame, area, provider, &placement) {
                frame.render_widget(Paragraph::new(provider.fallback()), area);
            }
        }
    }
}
fn field<'a>(v: &'a Value, name: &str) -> Result<&'a str, String> {
    v[name]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("Invalid {name}"))
}
pub(crate) struct Screen {
    mouse_enabled: bool,
}
impl Screen {
    pub(crate) fn enter(mouse: bool) -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(e) = execute!(stdout(), EnterAlternateScreen) {
            let _ = execute!(stdout(), LeaveAlternateScreen);
            let _ = disable_raw_mode();
            return Err(e);
        }
        if let Err(e) = execute!(stdout(), EnableBracketedPaste) {
            let _ = execute!(stdout(), DisableBracketedPaste);
            let _ = execute!(stdout(), LeaveAlternateScreen);
            let _ = disable_raw_mode();
            return Err(e);
        }
        if mouse && let Err(e) = execute!(stdout(), EnableMouseCapture) {
            let _ = execute!(stdout(), DisableMouseCapture);
            let _ = execute!(stdout(), DisableBracketedPaste);
            let _ = execute!(stdout(), LeaveAlternateScreen);
            let _ = disable_raw_mode();
            return Err(e);
        }
        Ok(Self {
            mouse_enabled: mouse,
        })
    }
    pub(crate) fn toggle_mouse(&mut self) -> io::Result<()> {
        if self.mouse_enabled {
            execute!(stdout(), DisableMouseCapture)?;
        } else {
            execute!(stdout(), EnableMouseCapture)?;
        }
        self.mouse_enabled = !self.mouse_enabled;
        Ok(())
    }
    pub(crate) fn mouse_enabled(&self) -> bool {
        self.mouse_enabled
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableMouseCapture);
        let _ = execute!(stdout(), DisableBracketedPaste);
        let _ = execute!(stdout(), LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

enum Work {
    Initialize(String, std::sync::Arc<std::fs::File>),
    Load(u64, Target),
    Send(u64, Target, String, Option<Value>, Option<String>),
    Older(u64, Target, String),
    Recover(u64),
    ForgetThread(u64),
    InspectPending(u64),
    Cancel(u64, String, String),
    RunStatus(u64, String, String),
}
struct MessagePage {
    messages: Vec<Value>,
    previous: Option<String>,
    run: Option<String>,
    run_status: Option<String>,
    status_detail: Vec<String>,
    raw_context_detail: Option<String>,
    context: crate::tui_context::ContextUsage,
}
enum Reply {
    Sent(u64, Target, Result<Option<String>, String>),
    RunStatus(u64, String, String, Result<Value, String>),
    AgentConfig(u64, String, Result<Value, String>),
    Recovered(u64, Result<String, String>),
    Cancelled(u64, String, Result<String, String>),
    PendingDescription(u64, Result<String, String>),
    Directory(Result<Vec<Entry>, String>),
    Threads(u64, String, Result<Vec<Entry>, String>),
    Messages(u64, Result<MessagePage, String>),
    Older(u64, Result<MessagePage, String>),
    Inventory(u64, String, Result<(Vec<Entry>, Vec<String>), String>),
}
enum RemoteWork {
    Initialize(String, u64),
    Inventory(String, Option<String>, u64),
    History(String, String, Option<String>, u64),
    Progress(String, String, u64),
    Delivery(String, String, u64),
    Usage(String, bool, u64),
    Create(crate::tui_local_view::RemoteCreateAction),
    Send(String, String, String, String, u64),
}
enum RemoteReply {
    Nodes(String, u64, Result<Vec<(String, String)>, String>),
    Inventory(String, u64, bool, Result<Value, String>),
    History(String, Option<String>, u64, Result<Value, String>),
    Progress(String, u64, Result<Value, String>),
    Delivery(String, u64, Result<Value, String>),
    Usage(String, u64, Result<Value, String>),
    Create(
        crate::tui_local_view::RemoteCreateAction,
        Result<Value, String>,
    ),
    Send(String, String, u64, Result<Value, String>),
}
fn run_ui(
    base: Url,
    origin: Url,
    file: PathBuf,
    preferred: Option<String>,
    create_config: bool,
    mut settings: crate::tui_settings::Settings,
) -> Result<(), String> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("pharos tui needs an interactive terminal".into());
    }
    let (tx, rx) = mpsc::channel();
    let (work_tx, work_rx) = mpsc::channel::<Work>();
    let (remote_tx, remote_rx) = mpsc::channel::<RemoteWork>();
    let (remote_reply_tx, remote_replies) = mpsc::channel::<RemoteReply>();
    let remote_base = base.clone();
    let remote_origin = origin.clone();
    let remote_file = file.clone();
    thread::spawn(move || {
        let mut client = None;
        while let Ok(work) = remote_rx.recv() {
            if let RemoteWork::Initialize(tenant, epoch) = work {
                client = match crate::tui_remote::RemoteClient::new(
                    remote_base.clone(),
                    remote_origin.clone(),
                    remote_file.clone(),
                    tenant.clone(),
                ) {
                    Ok(c) => {
                        let _ =
                            remote_reply_tx.send(RemoteReply::Nodes(tenant, epoch, c.list_nodes()));
                        Some(c)
                    }
                    Err(e) => {
                        let _ = remote_reply_tx.send(RemoteReply::Nodes(tenant, epoch, Err(e)));
                        None
                    }
                };
                continue;
            }
            let Some(client) = client.as_ref() else {
                continue;
            };
            match work {
                RemoteWork::Initialize(_, _) => unreachable!(),
                RemoteWork::Inventory(node, cursor, g) => {
                    let append = cursor.is_some();
                    let result = client.inventory_page(&node, cursor.as_deref());
                    let _ = remote_reply_tx.send(RemoteReply::Inventory(node, g, append, result));
                }
                RemoteWork::Delivery(node, id, g) => {
                    let result = client.delivery_options(&node, &id);
                    let _ = remote_reply_tx.send(RemoteReply::Delivery(node, g, result));
                }
                RemoteWork::Progress(node, id, g) => {
                    let result = client.progress(&node, &id);
                    let _ = remote_reply_tx.send(RemoteReply::Progress(node, g, result));
                }
                RemoteWork::History(node, id, cursor, g) => {
                    let result = client.history_page(&node, &id, cursor.as_deref());
                    let _ = remote_reply_tx.send(RemoteReply::History(node, cursor, g, result));
                }
                RemoteWork::Usage(node, refresh, g) => {
                    let result = client.usage(&node, refresh);
                    let _ = remote_reply_tx.send(RemoteReply::Usage(node, g, result));
                }
                RemoteWork::Send(node, session, text, request_id, g) => {
                    let result = client.send(&node, &session, &text, &request_id);
                    let _ = remote_reply_tx.send(RemoteReply::Send(node, session, g, result));
                }
                RemoteWork::Create(action) => {
                    use crate::tui_local_view::RemoteCreateAction;
                    let result = match &action {
                        RemoteCreateAction::Capabilities { node, .. } => client.capabilities(node),
                        RemoteCreateAction::Browse { node, path, .. } => client.browse(node, path),
                        RemoteCreateAction::Create { node, request, .. } => {
                            client.create_session(node, request)
                        }
                    };
                    let _ = remote_reply_tx.send(RemoteReply::Create(action, result));
                }
            }
        }
    });
    let state_dir = file.with_extension("tui-state");
    let worker_base = base.clone();
    let worker_origin = origin.clone();
    let worker_file = file.clone();
    let worker_state = state_dir.clone();
    thread::spawn(move || {
        let (tenant, _lock) = loop {
            match work_rx.recv() {
                Ok(Work::Initialize(tenant, lock)) => break (tenant, lock),
                Ok(_) => continue,
                Err(_) => return,
            }
        };
        let cookie = match crate::tenant_commands::read_session(
            &worker_file,
            &worker_base,
            &worker_origin,
        ) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send(Reply::Directory(Err(e)));
                return;
            }
        };
        let mut client = Client {
            base: worker_base,
            origin: worker_origin,
            cookie,
            principal: String::new(),
            tenant,
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(8))
                .build(),
            pending: worker_state.join("pending.json"),
        };
        let directory = client.load_principal().and_then(|_| client.directory());
        let _ = tx.send(Reply::Directory(directory));
        while let Ok(work) = work_rx.recv() {
            match work {
                Work::Initialize(_, _) => {}
                Work::Load(generation, target) => {
                    if let Target::Node(ref n) = target {
                        let _ =
                            tx.send(Reply::Inventory(generation, n.clone(), client.inventory(n)));
                        continue;
                    }
                    if let Target::Agent(ref c) = target {
                        let config = client.get(&["channels", c, "superagent"], None);
                        let _ = tx.send(Reply::AgentConfig(generation, c.clone(), config));
                    }
                    if let Target::Channel(ref c) = target {
                        let _ = tx.send(Reply::Threads(generation, c.clone(), client.threads(c)));
                    }
                    let _ = tx.send(Reply::Messages(generation, client.messages(&target, None)));
                }
                Work::RunStatus(generation, channel, run) => {
                    let result =
                        client.get(&["channels", &channel, "superagent", "runs", &run], None);
                    let _ = tx.send(Reply::RunStatus(generation, channel, run, result));
                }
                Work::Cancel(generation, channel, run) => {
                    let result = client.cancel_run(&channel, &run);
                    let _ = tx.send(Reply::Cancelled(generation, run, result));
                }
                Work::InspectPending(generation) => {
                    let _ = tx.send(Reply::PendingDescription(
                        generation,
                        client.pending_description(),
                    ));
                }
                Work::ForgetThread(generation) => {
                    let _ = tx.send(Reply::Recovered(
                        generation,
                        client.forget_pending_after_inspection(),
                    ));
                }
                Work::Recover(generation) => {
                    let _ = tx.send(Reply::Recovered(generation, client.recover()));
                }
                Work::Older(generation, target, cursor) => {
                    let _ = tx.send(Reply::Older(
                        generation,
                        client.messages(&target, Some(&cursor)),
                    ));
                }
                Work::Send(generation, target, body, consent, model) => {
                    let _ = tx.send(Reply::Sent(
                        generation,
                        target.clone(),
                        client.send_with_model(&target, &body, consent, model),
                    ));
                }
            }
        }
    });
    // Declare auth first so error unwinding restores the terminal before joining the worker.
    let mut auth: Option<crate::tui_cloud_auth::AuthHandle> = None;
    let mut screen = Screen::enter(true).map_err(|e| e.to_string())?;
    let mut local = crate::tui_local_view::LocalView::new();
    // Query once after entering raw mode, before the event loop reads stdin.
    let mut images = if provider_images_enabled() {
        crate::tui_images::TerminalImages::detect()
    } else {
        None
    };
    let mut image_view = None;
    let mut tab = 2usize;
    let mut cloud_tab = 0usize;
    let mut tabs = [ratatui::layout::Rect::default(); 4];
    let mut help_rect = ratatui::layout::Rect::default();
    let mut settings_rect = ratatui::layout::Rect::default();
    let mut mouse_rect = ratatui::layout::Rect::default();
    let mut help_open = false;
    let mut help_scroll = 0u16;
    let mut cloud_list_rect = ratatui::layout::Rect::default();
    let mut cloud_history_rect = ratatui::layout::Rect::default();
    let mut cloud_transcript_rect = ratatui::layout::Rect::default();
    let mut cloud_input_rect = ratatui::layout::Rect::default();
    let mut action_rects = [ratatui::layout::Rect::default(); 3];
    let mut consent_rects = [ratatui::layout::Rect::default(); 7];
    let mut model_rect = ratatui::layout::Rect::default();
    let mut consent_modal_rect = ratatui::layout::Rect::default();
    let mut agent_settings_rect = ratatui::layout::Rect::default();
    let mut cloud_ready = false;
    let mut auth_lines = vec!["Connecting…".to_string()];
    let mut workspaces: Vec<String> = Vec::new();
    let mut workspace_selection = 0usize;
    let mut login_layout = LoginLayout::default();
    let mut login_target: Option<LoginTarget> = None;
    let mut login_uri: Option<String> = None;
    let mut auth_abandoned = false;
    let mut reopen_machine_picker = false;
    let mut current_tenant: Option<String> = None;
    let mut remote_epoch = 0u64;
    let mut workspace_state = ListState::default();
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout())).map_err(|e| e.to_string())?;
    let mut entries: Vec<Entry> = Vec::new();
    let mut selected = 0usize;
    let mut generation = 0u64;
    let mut lines = vec!["Loading…".into()];
    let mut input = String::new();
    let mut input_cursor = crate::tui_input::EditorCursor::default();
    let mut show_directory = false;
    let mut last_refresh = std::time::Instant::now();
    let animation_start = std::time::Instant::now();
    let mut loading = false;
    let mut confirm_forget = false;
    let mut consent_mode = false;
    let mut editing_thread = false;
    let mut actions = [false; 4];
    let mut consent_thread = String::new();
    let mut consent_original = ([false; 4], String::new(), None::<String>);
    let mut selected_model: Option<String> = None;
    let mut agent_models: Vec<(String, String)> = Vec::new();
    let mut model_writable = false;
    let mut model_default: Option<String> = None;
    let mut model_generation = generation;
    let mut confirm_cancel = false;
    let mut last_run: Option<String> = None;
    let mut cancelled_unknown: Option<String> = None;
    let mut active: Option<Target> = None;
    let mut sending = false;
    let mut older_pending = false;
    let mut previous: Option<String> = None;
    let mut history_extended = false;
    let mut scroll_back: usize = 0;
    let mut cloud_messages: Option<Vec<Value>> = None;
    let mut transcript_state = crate::tui_conversation::TranscriptState::default();
    let mut cloud_cache = crate::tui_conversation::TranscriptCache::default();
    let mut cloud_cache_dirty = true;
    let mut tail_cache = crate::tui_conversation::TranscriptCache::default();
    let mut tail_cache_dirty = true;
    let mut cache_generation = generation;
    let mut cloud_scroll = 0usize;
    let mut context_usage = crate::tui_context::ContextUsage::default();
    let mut run_status: Option<String> = None;
    let mut status_detail: Vec<String> = Vec::new();
    let mut list_state = ListState::default();
    let mut live_stream: Option<crate::tui_stream::Stream> = None;
    let mut live_target: Option<crate::tui_stream::StreamTarget> = None;
    let mut attempted_stream: Option<crate::tui_stream::StreamTarget> = None;
    let mut accepted_run: Option<crate::tui_stream::StreamTarget> = None;
    let mut retry_target: Option<crate::tui_stream::StreamTarget> = None;
    let mut retry_count = 0u8;
    let mut retry_at: Option<std::time::Instant> = None;
    let mut partial: Option<(u64, String)> = None;
    let mut error_detail: Option<String> = None;
    let mut raw_context_detail: Option<String> = None;
    let mut details_open = false;
    let begin_auth = || -> Result<crate::tui_cloud_auth::AuthHandle, String> {
        if create_config && let Some(parent) = file.parent() {
            pharos_platform::create_private_dir(parent)
                .map_err(|_| "Cannot create private TUI configuration directory")?;
        }
        crate::tui_cloud_auth::start(
            base.clone(),
            origin.clone(),
            file.clone(),
            state_dir.clone(),
            preferred.clone(),
        )
    };
    loop {
        if model_generation != generation {
            agent_models.clear();
            selected_model = None;
            model_default = None;
            model_writable = false;
            model_generation = generation;
        }
        local.set_session_stream_auth(
            crate::tui_session_stream::RemoteAuth {
                base: base.clone(),
                origin: origin.clone(),
                session_file: file.clone(),
            },
            if cloud_ready {
                current_tenant.clone()
            } else {
                None
            },
        );
        local.refresh_session_stream(
            tab >= 2
                && !settings.open
                && !help_open
                && login_target.is_none()
                && !consent_mode
                && !details_open,
        );
        local.update();
        local.refresh_history_if_due(
            tab >= 2 && !settings.open && !help_open && login_target.is_none(),
        );
        local.refresh_machine_if_due(
            tab == 3
                && !settings.open
                && !help_open
                && login_target.is_none()
                && !consent_mode
                && !details_open,
        );
        if let Some(action) = local.take_action() {
            if !cloud_ready
                && !matches!(
                    &action,
                    crate::tui_local_view::LocalAction::OpenMachineSessions
                )
            {
                login_target = Some(LoginTarget::MachinePicker(tab));
                if auth.is_none() {
                    auth_abandoned = false;
                    login_uri = None;
                    auth_lines = vec!["Connecting…".into()];
                    match begin_auth() {
                        Ok(h) => auth = Some(h),
                        Err(e) => auth_lines = vec![e],
                    }
                }
                continue;
            }
            match action {
                crate::tui_local_view::LocalAction::NeedCloud => {
                    if let Some(tenant) = &current_tenant {
                        reopen_machine_picker = true;
                        let _ =
                            remote_tx.send(RemoteWork::Initialize(tenant.clone(), remote_epoch));
                    }
                }
                crate::tui_local_view::LocalAction::OpenMachineSessions => {
                    tab = 3;
                    local.open_machine_sessions();
                }
                crate::tui_local_view::LocalAction::Inventory(node, cursor, g) => {
                    let _ = remote_tx.send(RemoteWork::Inventory(node, cursor, g));
                }
                crate::tui_local_view::LocalAction::Delivery(node, id, g) => {
                    let _ = remote_tx.send(RemoteWork::Delivery(node.clone(), id.clone(), g));
                    let _ = remote_tx.send(RemoteWork::Progress(node, id, g));
                }
                crate::tui_local_view::LocalAction::Progress(node, id, g) => {
                    let _ = remote_tx.send(RemoteWork::Progress(node, id, g));
                }
                crate::tui_local_view::LocalAction::History(node, id, cursor, g) => {
                    let _ = remote_tx.send(RemoteWork::History(node, id, cursor, g));
                }
                crate::tui_local_view::LocalAction::Usage(node, refresh, g) => {
                    let _ = remote_tx.send(RemoteWork::Usage(node, refresh, g));
                }
                crate::tui_local_view::LocalAction::RemoteSend(node, session, text, g) => {
                    let request_id = uuid::Uuid::new_v4().to_string();
                    let _ = remote_tx.send(RemoteWork::Send(node, session, text, request_id, g));
                }
                crate::tui_local_view::LocalAction::Create(action) => {
                    let _ = remote_tx.send(RemoteWork::Create(action));
                }
            }
        }
        while let Ok(reply) = remote_replies.try_recv() {
            match reply {
                RemoteReply::Nodes(tenant, epoch, result) => {
                    if current_tenant.as_deref() != Some(tenant.as_str()) || epoch != remote_epoch {
                        continue;
                    }
                    match result {
                        Ok(nodes) => {
                            local.set_nodes_scoped(
                                nodes,
                                origin.origin().ascii_serialization(),
                                Some(tenant),
                            );
                            if std::mem::take(&mut reopen_machine_picker) {
                                local.open_picker();
                            }
                        }
                        Err(e) => auth_lines = vec![safe_text(&e)],
                    }
                }
                RemoteReply::Inventory(node, g, append, result) => {
                    local.remote_inventory(&node, g, result, append)
                }
                RemoteReply::History(node, cursor, g, result) => local.remote_history(&node, cursor, g, result),
                RemoteReply::Progress(node, g, result) => local.remote_progress(&node, g, result),
                RemoteReply::Delivery(node, g, result) => local.remote_delivery(&node, g, result),
                RemoteReply::Usage(node, g, result) => local.remote_usage(&node, g, result),
                RemoteReply::Create(action, result) => local.create_reply(action, result),
                RemoteReply::Send(node, session, g, result) => local.remote_sent(&node, &session, g, result),
            }
        }
        let mut auth_failed = false;
        if let Some(handle) = &auth {
            loop {
                let event = match handle.events.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if !cloud_ready && !auth_failed {
                            auth_lines =
                                vec!["Sign in stopped · select a cloud tab to retry".into()];
                            auth_failed = true;
                        }
                        break;
                    }
                };
                match event {
                    crate::tui_cloud_auth::AuthEvent::Notice { uri, user_code } => {
                        if auth_abandoned {
                            continue;
                        }
                        login_uri = Some(uri.clone());
                        auth_lines = vec![
                            format!("Open {}", safe_text(&uri)),
                            format!("Code: {}", safe_text(&user_code)),
                        ]
                    }
                    crate::tui_cloud_auth::AuthEvent::Workspaces(items) => {
                        if auth_abandoned {
                            continue;
                        }
                        login_uri = None;
                        workspaces = items;
                        workspace_selection = 0;
                        auth_lines = vec!["Choose a workspace".into()];
                    }
                    crate::tui_cloud_auth::AuthEvent::Ready { tenant } => {
                        if auth_abandoned {
                            continue;
                        }
                        auth_lines = vec![format!("Workspace: {}", safe_text(&tenant))];
                        if let Err(_) = handle
                            .commands
                            .try_send(crate::tui_cloud_auth::AuthCommand::AcceptReady)
                        {
                            handle.cancel();
                            auth_lines = vec!["Cannot complete sign in".into()];
                        }
                    }
                    crate::tui_cloud_auth::AuthEvent::Accepted { tenant, lock } => {
                        cloud_ready = true;
                        current_tenant = Some(tenant.clone());
                        remote_epoch = remote_epoch.wrapping_add(1);
                        local.set_nodes_scoped(
                            Vec::new(),
                            origin.origin().ascii_serialization(),
                            Some(tenant.clone()),
                        );
                        if let Some(target) = login_target.take() {
                            match target {
                                LoginTarget::CloudTab(next) => {
                                    tab = next;
                                    cloud_tab = next;
                                }
                                LoginTarget::MachinePicker(previous_tab) => {
                                    tab = previous_tab;
                                    reopen_machine_picker = true;
                                }
                            }
                        }
                        login_uri = None;
                        workspaces.clear();
                        let _ =
                            remote_tx.send(RemoteWork::Initialize(tenant.clone(), remote_epoch));
                        let _ = work_tx.send(Work::Initialize(tenant, lock));
                    }
                    crate::tui_cloud_auth::AuthEvent::Failed(error) => {
                        auth_lines = vec![safe_text(&error)];
                        auth_failed = true;
                    }
                }
            }
        }
        if auth_failed {
            auth_abandoned = false;
            login_uri = None;
            workspaces.clear();
            if let Some(mut handle) = auth.take() {
                if let Err(error) = handle.shutdown() {
                    auth_lines = vec![error];
                }
            }
        }
        while let Ok(reply) = rx.try_recv() {
            match reply {
                Reply::PendingDescription(g, result) if g == generation => {
                    sending = false;
                    match result {
                        Ok(message) => {
                            confirm_forget = true;
                            lines.push(safe_text(&message));
                        }
                        Err(e) => record_cloud_error(&mut lines, &mut error_detail, e, false),
                    }
                }
                Reply::Cancelled(g, run, result) if g == generation => {
                    sending = false;
                    match result {
                        Ok(status) => lines.push(status),
                        Err(e) => {
                            cancelled_unknown = Some(run);
                            record_cloud_error(&mut lines, &mut error_detail, e, true);
                        }
                    }
                }
                Reply::Recovered(g, result) if g == generation => {
                    sending = false;
                    match result {
                        Ok(message) => {
                            lines.push(message);
                        }
                        Err(e) => record_cloud_error(&mut lines, &mut error_detail, e, false),
                    }
                }
                Reply::Sent(g, sent_target, result) => {
                    sending = false;
                    if g == generation {
                        match result {
                            Ok(run) => {
                                if let (Some(run), Target::Agent(channel), Some(tenant)) =
                                    (run, &sent_target, &current_tenant)
                                {
                                    let target = crate::tui_stream::StreamTarget {
                                        generation: g,
                                        tenant: tenant.clone(),
                                        channel: channel.clone(),
                                        run: run.clone(),
                                    };
                                    accepted_run = Some(target);
                                    last_run = Some(run.clone());
                                    run_status = Some("accepted".into());
                                    let _ = work_tx.send(Work::RunStatus(g, channel.clone(), run));
                                }
                                input.clear();
                                input_cursor = Default::default();
                                selected_model = None;
                                history_extended = false;
                                scroll_back = 0;
                                actions = [false; 4];
                                consent_thread.clear();
                                lines = vec!["Sent".into()];
                                if let Some(target) = active.clone() {
                                    let _ = work_tx.send(Work::Load(generation, target));
                                }
                            }
                            Err(e) => record_cloud_error(&mut lines, &mut error_detail, e, true),
                        }
                    }
                }
                Reply::RunStatus(g, channel, run, result)
                    if accepted_run.as_ref().is_some_and(|t| {
                        t.generation == g
                            && t.channel == channel
                            && t.run == run
                            && current_tenant.as_ref() == Some(&t.tenant)
                    }) && g == generation =>
                {
                    match result {
                        Ok(value) => {
                            if let Some(status) = value["status"].as_str() {
                                run_status = Some(safe_text(status));
                            }
                        }
                        Err(e) if e == "HTTP 401" || e == "HTTP 403" => {
                            generation += 1;
                            loading = false;
                            accepted_run = None;
                            partial = None;
                            cloud_cache_dirty = true;
                            live_stream = None;
                            live_target = None;
                            last_run = None;
                            run_status = None;
                            cloud_messages = None;
                            record_cloud_error(&mut lines, &mut error_detail, e, false);
                        }
                        Err(_) => {}
                    }
                }
                Reply::AgentConfig(g, channel, Ok(value))
                    if g == generation
                        && matches!(&active, Some(Target::Agent(c)) if c == &channel) =>
                {
                    if model_generation != generation {
                        selected_model = None;
                        model_generation = generation;
                    }
                    let config = &value["superagent"]["inputConfig"];
                    model_writable = config["model"]["writable"] == true;
                    model_default = config["model"]["current"].as_str().map(safe_text);
                    agent_models = if model_writable {
                        config["models"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|m| {
                                Some((m["id"].as_str()?.to_owned(), safe_text(m["name"].as_str()?)))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if selected_model.as_ref().is_some_and(|id| {
                        !agent_models.iter().any(|(candidate, _)| candidate == id)
                    }) {
                        selected_model = None;
                    }
                }
                Reply::Directory(Ok(v)) => {
                    cloud_messages = None;
                    context_usage = Default::default();
                    run_status = None;
                    status_detail.clear();
                    raw_context_detail = None;
                    last_run = None;
                    scroll_back = 0;
                    history_extended = false;
                    previous = None;
                    entries = v;
                    if let Some(i) = entries
                        .iter()
                        .position(|e| target_in_tab(&e.target, cloud_tab))
                    {
                        selected = i;
                        let target = entries[i].target.clone();
                        generation += 1;
                        error_detail = None;
                        active = Some(target.clone());
                        let _ = work_tx.send(Work::Load(generation, target));
                    } else {
                        active = None;
                        lines = vec![
                            if cloud_tab == 0 {
                                "No Super Agents"
                            } else {
                                "No Channels"
                            }
                            .into(),
                        ];
                    }
                }
                Reply::Directory(Err(e)) => {
                    record_cloud_error(&mut lines, &mut error_detail, e, false)
                }
                Reply::Inventory(g, node, Ok((v, status))) if g == generation => {
                    loading = false;
                    entries.retain(|e| !matches!(&e.target,Target::Session(n,_) if n==&node));
                    if let Some(pos) = entries
                        .iter()
                        .position(|e| e.target == Target::Node(node.clone()))
                    {
                        entries.splice(pos + 1..pos + 1, v);
                    }
                    lines = status;
                }
                Reply::Inventory(g, _, Err(e)) if g == generation => {
                    loading = false;
                    record_cloud_error(&mut lines, &mut error_detail, e, false);
                }
                Reply::Threads(g, channel, Ok(v))
                    if thread_reply_matches(g, generation, &channel, active.as_ref()) =>
                {
                    splice_threads(&mut entries, &channel, v, &mut selected);
                }
                Reply::Threads(g, channel, Err(e))
                    if thread_reply_matches(g, generation, &channel, active.as_ref()) =>
                {
                    record_cloud_error(&mut lines, &mut error_detail, e, false)
                }
                Reply::Messages(g, Ok(mut page)) if g == generation => {
                    dedup_message_ids(&mut page.messages);
                    loading = false;
                    if scroll_back > 0 || history_extended {
                        continue;
                    }
                    let current_accepted = accepted_run.as_ref().filter(|t| {
                        t.generation == generation
                            && current_tenant.as_ref() == Some(&t.tenant)
                            && matches!(&active, Some(Target::Agent(c)) if c == &t.channel)
                    });
                    if reconcile_run_projection(
                        current_accepted.map(|t| t.run.as_str()),
                        page.run.as_deref(),
                    ) {
                        last_run = page.run;
                        if page.run_status.is_some() {
                            run_status = page.run_status;
                        }
                    }
                    status_detail = page.status_detail;
                    raw_context_detail = page.raw_context_detail;
                    context_usage = page.context;
                    if cloud_messages.as_ref() != Some(&page.messages) {
                        cloud_cache_dirty = true;
                    }
                    cloud_messages = Some(page.messages);
                    lines.clear();
                    error_detail = None;
                    previous = page.previous;
                }
                Reply::Older(g, result) if g == generation => {
                    older_pending = false;
                    match result {
                        Ok(mut page) => {
                            history_extended = true;
                            push_cloud_notice(&mut lines, "Older pages · End: latest");
                            if let Some(old) = cloud_messages.take() {
                                page.messages.extend(old);
                            }
                            dedup_message_ids(&mut page.messages);
                            cloud_cache_dirty = true;
                            cloud_messages = Some(page.messages);
                            previous = page.previous;
                        }
                        Err(e) => {
                            if keeps_messages_on_history_error(cloud_messages.is_some(), &e) {
                                push_cloud_notice(&mut lines, "Older messages unavailable · retry");
                            } else {
                                clear_cloud_history_state(
                                    &mut cloud_messages,
                                    &mut context_usage,
                                    &mut run_status,
                                    &mut status_detail,
                                    &mut raw_context_detail,
                                    &mut last_run,
                                    &mut previous,
                                    &mut history_extended,
                                    &mut scroll_back,
                                    &mut partial,
                                    &mut live_target,
                                    &mut attempted_stream,
                                );
                                live_stream = None;
                                record_cloud_error(&mut lines, &mut error_detail, e, false);
                            }
                        }
                    }
                }
                Reply::Messages(g, Err(e)) if g == generation => {
                    loading = false;
                    if keeps_messages_on_history_error(cloud_messages.is_some(), &e) {
                        // Keep the transcript and the last run status so the next
                        // tick can retry instead of freezing on one bad poll.
                        push_cloud_notice(&mut lines, "Refresh failed · showing last messages");
                    } else {
                        if e == "HTTP 401" || e == "HTTP 403" {
                            generation += 1;
                            accepted_run = None;
                            cloud_cache.clear();
                            cloud_cache_dirty = true;
                        }
                        clear_cloud_history_state(
                            &mut cloud_messages,
                            &mut context_usage,
                            &mut run_status,
                            &mut status_detail,
                            &mut raw_context_detail,
                            &mut last_run,
                            &mut previous,
                            &mut history_extended,
                            &mut scroll_back,
                            &mut partial,
                            &mut live_target,
                            &mut attempted_stream,
                        );
                        live_stream = None;
                        record_cloud_error(&mut lines, &mut error_detail, e, false);
                    }
                }
                _ => {}
            }
        }
        if accepted_run.as_ref().is_some_and(|t| {
            t.generation != generation
                || current_tenant.as_ref() != Some(&t.tenant)
                || !matches!(&active, Some(Target::Agent(c)) if c == &t.channel)
        }) {
            accepted_run = None;
        }
        if cache_generation != generation {
            partial = None;
            tail_cache.clear();
            tail_cache_dirty = true;
            cloud_cache.clear();
            cloud_cache_dirty = true;
            cache_generation = generation;
        }
        let wanted = match (&active, &last_run, &current_tenant) {
            (Some(Target::Agent(channel)), Some(run), Some(tenant))
                if tab == 0
                    && cloud_ready
                    && scroll_back == 0
                    && !history_extended
                    && should_poll_run(run_status.as_deref()) =>
            {
                Some(crate::tui_stream::StreamTarget {
                    generation,
                    tenant: tenant.clone(),
                    channel: channel.clone(),
                    run: run.clone(),
                })
            }
            _ => None,
        };
        if wanted != retry_target {
            retry_target = wanted.clone();
            retry_count = 0;
            retry_at = None;
        }
        if live_target.is_some() && wanted != live_target {
            live_stream = None;
            live_target = None;
            tail_cache_dirty |= partial.is_some();
            partial = None;
            tail_cache.clear();
        }
        if wanted.is_none() {
            attempted_stream = None;
        }
        if let Some(target) = wanted.clone() {
            if live_stream.is_none()
                && attempted_stream.as_ref() != Some(&target)
                && retry_at.is_none_or(|t| std::time::Instant::now() >= t)
            {
                attempted_stream = Some(target.clone());
                if let (Ok(cookie), Some(tenant)) = (
                    crate::tenant_commands::read_session(&file, &base, &origin),
                    current_tenant.clone(),
                ) {
                    live_stream = Some(crate::tui_stream::Stream::start(
                        base.clone(),
                        origin.clone(),
                        cookie,
                        tenant,
                        target.clone(),
                    ));
                    live_target = Some(target);
                }
            }
        }
        if let Some(update) = live_stream.as_ref().and_then(|stream| stream.take()) {
            if wanted.as_ref() == Some(&update.target) {
                match update.event {
                    crate::tui_stream::StreamEvent::Partial { turn, text } => {
                        let next = Some((turn, safe_text(&text)));
                        if partial != next {
                            tail_cache_dirty = true;
                        }
                        partial = next;
                    }
                    crate::tui_stream::StreamEvent::Reset => {
                        tail_cache_dirty |= partial.is_some();
                        partial = None;
                        tail_cache.clear();
                    }
                    crate::tui_stream::StreamEvent::Terminal => {
                        if let Some(run) = &accepted_run {
                            let _ = work_tx.send(Work::RunStatus(
                                generation,
                                run.channel.clone(),
                                run.run.clone(),
                            ));
                        }
                        partial = None;
                        tail_cache.clear();
                        tail_cache_dirty = true;
                        live_stream = None;
                        live_target = None;
                        if let Some(target) = active.clone() {
                            loading = true;
                            let _ = work_tx.send(Work::Load(generation, target));
                        }
                    }
                    crate::tui_stream::StreamEvent::Unavailable => {
                        partial = None;
                        tail_cache.clear();
                        tail_cache_dirty = true;
                        live_stream = None;
                        live_target = None;
                        if let Some(delay) = retry_delay(retry_count) {
                            retry_at = Some(std::time::Instant::now() + delay);
                            retry_count += 1;
                            attempted_stream = None;
                        }
                    }
                    crate::tui_stream::StreamEvent::AccessDenied => {
                        generation += 1;
                        loading = false;
                        partial = None;
                        tail_cache.clear();
                        tail_cache_dirty = true;
                        live_stream = None;
                        live_target = None;
                        accepted_run = None;
                        last_run = None;
                        run_status = None;
                        cloud_messages = None;
                        push_cloud_notice(&mut lines, "Access unavailable");
                    }
                }
            }
        }
        if !sending
            && !loading
            && last_refresh.elapsed() >= Duration::from_secs(5)
            && should_auto_refresh(
                active.as_ref(),
                tab,
                cloud_ready,
                settings.open
                    || help_open
                    || login_target.is_some()
                    || consent_mode
                    || details_open,
                scroll_back,
                history_extended,
                run_status.as_deref(),
            )
        {
            if let Some(target) = active.clone() {
                loading = true;
                if let Some(run) = accepted_run.as_ref().filter(|t| t.generation == generation) {
                    let _ = work_tx.send(Work::RunStatus(
                        generation,
                        run.channel.clone(),
                        run.run.clone(),
                    ));
                }
                let _ = work_tx.send(Work::Load(generation, target));
            }
            last_refresh = std::time::Instant::now();
        }
        terminal
            .draw(|f| {
                let image_state = (tab, f.area());
                if image_view != Some(image_state) {
                    if let Some(images) = &mut images {
                        images.invalidate();
                    }
                    image_view = Some(image_state);
                }
                f.render_widget(Paragraph::new("").style(crate::tui_style::base()), f.area());
                (|| {
                    let outer = crate::tui_style::page_areas(f.area());
                    (tabs, help_rect, mouse_rect, settings_rect) =
                        crate::tui_layout::navigation(f, outer[0], tab, screen.mouse_enabled());
                    if tab >= 2 {
                        if images.is_some()
                            && !help_open
                            && !settings.open
                            && login_target.is_none()
                        {
                            local.set_image_providers(&[
                                "codex",
                                "claude",
                                "claude code",
                                "claude-code",
                                "claudecode",
                                "dsh",
                                "deepseek",
                                "agy",
                                "antigravity",
                            ]);
                        } else {
                            local.set_image_providers(&[]);
                        }
                        local.set_recent_limits(settings.recent_limits());
                        local.draw(f, outer[1]);
                        if !help_open && !settings.open && login_target.is_none() {
                            if let Some(images) = &mut images {
                                draw_provider_images(f, images, local.visible_provider_slots());
                            }
                        }
                        return;
                    }
                    let cloud_parts = [ratatui::layout::Rect::default(), outer[1]];
                    action_rects = [ratatui::layout::Rect::default(); 3];
                    let body = {
                        let chunks = crate::tui_layout::panes(cloud_parts[1]);
                        f.render_widget(crate::tui_style::sidebar(), chunks[0]);
                        cloud_list_rect = chunks[0];
                        let items: Vec<_> = entries
                            .iter()
                            .enumerate()
                            .filter(|(_, e)| target_in_tab(&e.target, cloud_tab))
                            .map(|(i, e)| {
                                ListItem::new(format!(
                                    "{} {}",
                                    if i == selected { "›" } else { " " },
                                    cloud_sidebar_label(e)
                                ))
                            })
                            .collect();
                        list_state.select(
                            entries
                                .iter()
                                .enumerate()
                                .filter(|(_, e)| target_in_tab(&e.target, cloud_tab))
                                .position(|(i, _)| i == selected),
                        );
                        f.render_stateful_widget(
                            List::new(items)
                                .highlight_style(
                                    crate::tui_style::accent()
                                        .add_modifier(ratatui::style::Modifier::REVERSED),
                                )
                                .block(crate::tui_style::panel("").border_style(
                                    if show_directory {
                                        crate::tui_style::accent()
                                    } else {
                                        crate::tui_style::muted()
                                    },
                                )),
                            chunks[0],
                            &mut list_state,
                        );
                        chunks[1]
                    };
                    if !cloud_ready {
                        f.render_widget(Paragraph::new("Sign in required"), body);
                        return;
                    }
                    let draft_layout = crate::tui_input::layout(
                        &input,
                        usize::from(body.width.saturating_sub(2)),
                        &input_cursor,
                    );
                    let draft_rows = &draft_layout.rows;
                    let has_context = matches!(active, Some(Target::Agent(_)));
                    let draft_lines =
                        draft_rows
                            .len()
                            .saturating_add(if has_context { 3 } else { 2 });
                    let max_editor = body.height.saturating_sub(3).min(9).max(3);
                    let editor_height = (draft_lines.min(u16::MAX as usize) as u16)
                        .max(if has_context { 4 } else { 3 })
                        .min(max_editor);
                    let right = crate::tui_layout::conversation(body, 0, editor_height);
                    cloud_history_rect = right[0];
                    cloud_transcript_rect = ratatui::layout::Rect::default();
                    cloud_input_rect = right[2];
                    if mouse_send_enabled(
                        sending,
                        show_directory,
                        consent_mode,
                        active.as_ref(),
                        &input,
                    ) && right[2].width >= 12
                    {
                        action_rects[2] =
                            ratatui::layout::Rect::new(right[2].right() - 7, right[2].y, 6, 1);
                    }
                    let active_title = entries
                        .iter()
                        .find(|e| Some(&e.target) == active.as_ref())
                        .map(cloud_entry_title)
                        .unwrap_or_else(|| "Conversation".into());
                    {
                        let thinking = tab == 0
                            && partial.is_none()
                            && matches!(
                                run_status.as_deref(),
                                Some("accepted" | "running" | "waiting")
                            );
                        let (transcript_area, thinking_area) =
                            cloud_transcript_areas(right[0], thinking);
                        cloud_transcript_rect = transcript_area;
                        let height = usize::from(cloud_transcript_rect.height);
                        f.render_widget(crate::tui_layout::object_title(&active_title), right[0]);
                        if let Some(row) = thinking_area {
                            let dots = ".".repeat(
                                (animation_start.elapsed().as_millis() / 400 % 3 + 1) as usize,
                            );
                            f.render_widget(
                                Paragraph::new(format!("Thinking{dots}"))
                                    .style(crate::tui_style::muted()),
                                row,
                            );
                        }
                        if cloud_messages.is_some() || partial.is_some() {
                            if cloud_cache_dirty {
                                let _ = cloud_cache.replace_messages(cloud_messages.as_deref().unwrap_or(&[]));
                                cloud_cache_dirty = false;
                            }
                            if tail_cache_dirty {
                                tail_cache.clear();
                                if let Some((_, text)) = &partial {
                                    let message = json!({"role":"assistant", "author":{"kind":"superagent"}, "body":text});
                                    let _ = tail_cache.replace_messages(std::slice::from_ref(&message));
                                }
                                tail_cache_dirty = false;
                            }
                            if let Some(rendered) = cloud_cache.render(
                                &transcript_state,
                                cloud_transcript_rect.width,
                                crate::tui_conversation::theme_key(),
                            ) {
                                let tail = tail_cache.render(&transcript_state, cloud_transcript_rect.width, crate::tui_conversation::theme_key());
                                let notices: Vec<_> = lines.iter().map(|notice| ratatui::text::Line::raw(safe_text(notice))).collect();
                                let visual_lines = crate::tui_conversation::combined_viewport(rendered, tail, &[], &notices, 0, height, cloud_transcript_rect.width).line_count;
                                cloud_scroll = transcript_scroll(visual_lines, height, scroll_back);
                                let view = crate::tui_conversation::combined_viewport(rendered, tail, &[], &notices, cloud_scroll, height, cloud_transcript_rect.width);
                                f.render_widget(
                                    Paragraph::new(view.text)
                                        .wrap(Wrap { trim: false })
                                        .scroll((view.scroll, 0)),
                                    cloud_transcript_rect,
                                );
                                crate::tui_style::draw_scrollbar(
                                    f,
                                    cloud_transcript_rect,
                                    visual_lines,
                                    cloud_scroll,
                                    height,
                                );
                            }
                        } else {
                            cloud_cache.clear();
                            tail_cache.clear();
                            cloud_cache_dirty = true;
                            tail_cache_dirty = true;
                            let paragraph =
                                Paragraph::new(lines.join("\n\n")).wrap(Wrap { trim: false });
                            let visual_lines = paragraph.line_count(cloud_transcript_rect.width);
                            let bottom =
                                visual_lines.saturating_sub(height).min(u16::MAX as usize) as u16;
                            cloud_scroll = usize::from(bottom).saturating_sub(scroll_back);
                            f.render_widget(
                                paragraph.scroll((cloud_scroll as u16, 0)),
                                cloud_transcript_rect,
                            );
                            crate::tui_style::draw_scrollbar(
                                f,
                                cloud_transcript_rect,
                                visual_lines,
                                cloud_scroll,
                                height,
                            );
                        }
                    }
                    agent_settings_rect = ratatui::layout::Rect::default();
                    if matches!(active, Some(Target::Agent(_)))
                        && right[0].width >= 14
                        && right[0].height >= 3
                    {
                        agent_settings_rect = ratatui::layout::Rect::new(
                            right[0].right() - 12,
                            right[0].y + 1,
                            11,
                            1,
                        );
                        f.render_widget(
                            Paragraph::new("[Settings]").style(crate::tui_style::accent()),
                            agent_settings_rect,
                        );
                    }
                    let action_label = if actions.iter().any(|v| *v) {
                        format!(
                            "Message · {} public action(s) selected · Ctrl-P to review",
                            actions.iter().filter(|v| **v).count()
                        )
                    } else {
                        "Message · Enter to send".into()
                    };
                    let visible_rows = usize::from(right[2].height.saturating_sub(2));
                    let draft_display = draft_rows
                        .iter()
                        .skip(draft_layout.visible_start(visible_rows))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n");
                    let composer = cloud_input_panel(if sending {
                        "Sending…"
                    } else if show_directory {
                        "Choose context · Enter"
                    } else {
                        action_label.as_str()
                    });
                    let composer_inner = cloud_composer_inner(right[2]);
                    f.render_widget(Paragraph::new(draft_display).block(composer), right[2]);
                    if has_context && right[2].height >= 3 && right[2].width > 2 {
                        let footer = ratatui::layout::Rect::new(
                            right[2].x + 1,
                            right[2].bottom() - 1,
                            right[2].width - 2,
                            1,
                        );
                        context_usage.render_footer(f, footer);
                    }
                    if action_rects[2].width > 0 {
                        f.render_widget(
                            Paragraph::new("[Send]").style(crate::tui_style::accent()),
                            action_rects[2],
                        );
                    }
                    if !show_directory
                        && !sending
                        && !consent_mode
                        && !settings.open
                        && !help_open
                        && login_target.is_none()
                    {
                        let mut cursor_inner = composer_inner;
                        cursor_inner.height = cursor_inner.height.min(visible_rows as u16);
                        if let Some(cursor) = draft_layout.position(cursor_inner) {
                            f.set_cursor_position(cursor);
                        }
                    }
                })();
                if consent_mode && tab == 0 {
                    let full = f.area();
                    let width = full.width.min(56);
                    let height = full.height.min(12);
                    consent_modal_rect = ratatui::layout::Rect::new(
                        full.x + (full.width - width) / 2,
                        full.y + (full.height - height) / 2,
                        width,
                        height,
                    );
                    f.render_widget(ratatui::widgets::Clear, consent_modal_rect);
                    let panel = crate::tui_style::dialog("Super Agent settings · next message");
                    let inner = panel.inner(consent_modal_rect);
                    f.render_widget(panel, consent_modal_rect);
                    let rows = Layout::vertical([
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Min(0),
                    ])
                    .split(inner);
                    consent_rects.copy_from_slice(&rows[..7]);
                    model_rect = rows[7];
                    let labels = [
                        format!("[{}] Create thread", if actions[0] { "x" } else { " " }),
                        format!("[{}] Create task", if actions[1] { "x" } else { " " }),
                        format!("[{}] Publish message", if actions[2] { "x" } else { " " }),
                        format!("[{}] Dispatch task", if actions[3] { "x" } else { " " }),
                        format!(
                            "Thread ID: {}{}",
                            safe_text(&consent_thread),
                            if editing_thread { "_" } else { "" }
                        ),
                        if actions[1..].iter().any(|v| *v) && consent_thread.trim().is_empty() {
                            "[Save · Thread ID required]".into()
                        } else {
                            "[Save]".into()
                        },
                        "[Cancel]".into(),
                    ];
                    for (rect, label) in rows.iter().zip(labels) {
                        f.render_widget(Paragraph::new(label), *rect);
                    }
                    let chosen = selected_model
                        .as_ref()
                        .and_then(|id| {
                            agent_models
                                .iter()
                                .find(|(candidate, _)| candidate == id)
                                .map(|(_, name)| name.as_str())
                        })
                        .or(model_default.as_deref())
                        .unwrap_or("Unavailable");
                    f.render_widget(
                        Paragraph::new(format!(
                            "Model: {}{}",
                            chosen,
                            if model_writable && !agent_models.is_empty() {
                                " · m to change"
                            } else {
                                " · read only"
                            }
                        )),
                        model_rect,
                    );
                }
                if login_target.is_some() {
                    login_layout = draw_login(
                        f,
                        &auth_lines,
                        &workspaces,
                        workspace_selection,
                        &mut workspace_state,
                        login_uri.is_some(),
                        auth.is_none(),
                    );
                }
                if help_open {
                    draw_help(f, tab, help_scroll);
                }
                if details_open && tab < 2 {
                    let full = f.area();
                    let width = full.width.saturating_mul(70) / 100;
                    let height = full.height.saturating_mul(50) / 100;
                    let area = ratatui::layout::Rect::new(
                        full.x + (full.width - width) / 2,
                        full.y + (full.height - height) / 2,
                        width,
                        height,
                    );
                    f.render_widget(ratatui::widgets::Clear, area);
                    f.render_widget(
                        Paragraph::new(
                            [error_detail.as_deref(), raw_context_detail.as_deref()]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join("\n"),
                        )
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title("Details · Esc")),
                        area,
                    );
                }
                if settings.open {
                    settings.set_context(screen.mouse_enabled());
                    settings.draw(f, f.area());
                }
            })
            .map_err(|e| e.to_string())?;
        if event::poll(Duration::from_millis(100)).map_err(|e| e.to_string())? {
            let mut event = event::read().map_err(|e| e.to_string())?;
            if settings.open {
                if matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
                {
                    break;
                }
                match settings.handle(&event) {
                    crate::tui_settings::SettingsAction::ToggleMouse => {
                        screen.toggle_mouse().map_err(|e| e.to_string())?
                    }
                    crate::tui_settings::SettingsAction::None => {}
                }
                continue;
            }
            if details_consumes(&event, &mut details_open) {
                continue;
            }
            if consent_mode {
                if let Event::Mouse(mouse) = &event {
                    if mouse.kind
                        == crossterm::event::MouseEventKind::Down(
                            crossterm::event::MouseButton::Left,
                        )
                    {
                        let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
                        if model_rect.contains(pos) && model_writable && !agent_models.is_empty() {
                            editing_thread = false;
                            event = Event::Key(crossterm::event::KeyEvent::new(
                                KeyCode::Char('m'),
                                KeyModifiers::NONE,
                            ));
                        } else {
                            match agent_settings_click(pos, consent_modal_rect, &consent_rects) {
                                AgentSettingsClick::Cancel => {
                                    consent_mode = false;
                                    editing_thread = false;
                                    actions = consent_original.0;
                                    consent_thread = consent_original.1.clone();
                                    selected_model = consent_original.2.clone();
                                    continue;
                                }
                                AgentSettingsClick::Action(code) => {
                                    editing_thread = false;
                                    event = Event::Key(crossterm::event::KeyEvent::new(
                                        code,
                                        KeyModifiers::NONE,
                                    ));
                                }
                                AgentSettingsClick::Ignore => continue,
                            }
                        }
                    } else {
                        continue;
                    }
                }
                if matches!(&event, Event::Key(k) if matches!(k.code, KeyCode::F(_))) {
                    continue;
                }
            }
            let agent_settings_click = matches!(&event, Event::Mouse(m) if m.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) && agent_settings_rect.contains(ratatui::layout::Position::new(m.column, m.row)));
            if agent_settings_click
                && tab == 0
                && !sending
                && !consent_mode
                && !help_open
                && login_target.is_none()
            {
                consent_original = (actions, consent_thread.clone(), selected_model.clone());
                consent_mode = true;
                editing_thread = false;
                continue;
            }
            let settings_key = matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::F(5));
            let settings_click = matches!(&event, Event::Mouse(m) if m.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) && settings_rect.contains(ratatui::layout::Position::new(m.column,m.row)));
            if login_target.is_none()
                && !help_open
                && !consent_mode
                && (settings_key || settings_click)
            {
                local.cancel_pending_forget();
                confirm_cancel = false;
                confirm_forget = false;
                settings.show();
                continue;
            }
            if !matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::Char('x') && k.modifiers == KeyModifiers::CONTROL)
            {
                local.cancel_pending_forget();
            }
            if let Event::Key(k) = &event {
                if k.kind == KeyEventKind::Press
                    && k.code == KeyCode::Char('c')
                    && k.modifiers.contains(KeyModifiers::CONTROL)
                {
                    break;
                }
                let browse_help = login_target.is_none()
                    && !consent_mode
                    && ((tab >= 2 && local.help_shortcut_allowed()) || (tab < 2 && show_directory));
                if k.kind == KeyEventKind::Press
                    && (k.code == KeyCode::F(6) || (k.code == KeyCode::Char('?') && browse_help))
                {
                    help_open = !help_open;
                    help_scroll = 0;
                    confirm_cancel = false;
                    confirm_forget = false;
                    continue;
                }
            }
            if matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::F(9))
                && tab < 2
                && (error_detail.is_some() || raw_context_detail.is_some())
            {
                details_open = true;
                continue;
            }
            if help_open {
                match &event {
                    Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
                        KeyCode::Esc => help_open = false,
                        KeyCode::Up => help_scroll = help_scroll.saturating_sub(1),
                        KeyCode::Down => {
                            help_scroll = help_scroll
                                .saturating_add(1)
                                .min(help_lines(tab).len().saturating_sub(1) as u16)
                        }
                        KeyCode::PageUp => help_scroll = help_scroll.saturating_sub(8),
                        KeyCode::PageDown => {
                            help_scroll = help_scroll
                                .saturating_add(8)
                                .min(help_lines(tab).len().saturating_sub(1) as u16)
                        }
                        _ => {}
                    },
                    Event::Mouse(m) => match m.kind {
                        crossterm::event::MouseEventKind::ScrollUp => {
                            help_scroll = help_scroll.saturating_sub(1)
                        }
                        crossterm::event::MouseEventKind::ScrollDown => {
                            help_scroll = help_scroll
                                .saturating_add(1)
                                .min(help_lines(tab).len().saturating_sub(1) as u16)
                        }
                        _ => {}
                    },
                    _ => {}
                }
                continue;
            }
            if login_target.is_none()
                && matches!(&event, Event::Mouse(m) if m.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) && help_rect.contains(ratatui::layout::Position::new(m.column, m.row)))
            {
                help_open = true;
                help_scroll = 0;
                confirm_cancel = false;
                confirm_forget = false;
                continue;
            }
            if login_target.is_none()
                && matches!(&event, Event::Mouse(m) if m.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) && mouse_rect.contains(ratatui::layout::Position::new(m.column, m.row)))
            {
                screen.toggle_mouse().map_err(|e| e.to_string())?;
                continue;
            }
            if matches!(event, Event::Mouse(_)) {
                confirm_cancel = false;
                confirm_forget = false;
            }
            if login_target.is_some() {
                let mut cancel = false;
                let mut primary = false;
                let mut choose_workspace = false;
                match &event {
                    Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
                        KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                        KeyCode::F(7) => {
                            screen.toggle_mouse().map_err(|e| e.to_string())?;
                        }
                        KeyCode::Esc => cancel = true,
                        KeyCode::Up => workspace_selection = workspace_selection.saturating_sub(1),
                        KeyCode::Down => {
                            workspace_selection = workspace_selection
                                .saturating_add(1)
                                .min(workspaces.len().saturating_sub(1))
                        }
                        KeyCode::Enter if !workspaces.is_empty() => choose_workspace = true,
                        KeyCode::Enter | KeyCode::Char('o') => primary = true,
                        _ => {}
                    },
                    Event::Mouse(mouse)
                        if matches!(
                            mouse.kind,
                            crossterm::event::MouseEventKind::Down(
                                crossterm::event::MouseButton::Left
                            )
                        ) =>
                    {
                        let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
                        cancel = login_layout.cancel.contains(pos);
                        primary = login_layout.primary.contains(pos);
                        if login_layout.workspaces.contains(pos) {
                            let i = workspace_state.offset()
                                + usize::from(mouse.row - login_layout.workspaces.y);
                            if i < workspaces.len() {
                                workspace_selection = i;
                                choose_workspace = true;
                            }
                        }
                    }
                    _ => {}
                }
                if cancel {
                    login_target = None;
                    login_uri = None;
                    workspaces.clear();
                    auth_abandoned = true;
                    if let Some(handle) = &auth {
                        handle.cancel();
                    }
                } else if choose_workspace {
                    if let (Some(handle), Some(id)) = (&auth, workspaces.get(workspace_selection)) {
                        let _ = handle.commands.try_send(
                            crate::tui_cloud_auth::AuthCommand::SelectWorkspace(id.clone()),
                        );
                    }
                } else if primary {
                    if let Some(uri) = &login_uri {
                        crate::node_onboarding::open_browser(uri);
                    } else if auth.is_none() {
                        auth_abandoned = false;
                        auth_lines = vec!["Connecting…".into()];
                        match begin_auth() {
                            Ok(h) => auth = Some(h),
                            Err(e) => auth_lines = vec![e],
                        }
                    }
                }
                continue;
            }
            let clicked = if let Event::Mouse(mouse) = &event {
                if matches!(
                    mouse.kind,
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                ) {
                    tabs.iter().position(|r| {
                        r.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let shortcut = navigation_tab(&event);
            if let Some(next) = clicked.or(shortcut) {
                if tab < 2 && (sending || consent_mode) {
                    continue;
                }
                if next < 2 && next != cloud_tab && !draft_allows_switch(&input, &actions) {
                    lines.push(
                        "Finish or clear the current draft before switching conversations".into(),
                    );
                    continue;
                }
                if next < 2 && !cloud_ready {
                    login_target = Some(LoginTarget::CloudTab(next));
                    if auth.is_none() {
                        auth_abandoned = false;
                        login_uri = None;
                        auth_lines = vec!["Connecting…".into()];
                        match begin_auth() {
                            Ok(h) => auth = Some(h),
                            Err(e) => auth_lines = vec![e],
                        }
                    }
                    continue;
                }
                let change_cloud_target = next < 2 && (next != cloud_tab || active.is_none());
                tab = next;
                if tab < 2 {
                    cloud_tab = tab;
                    if cloud_ready && change_cloud_target {
                        cloud_messages = None;
                        context_usage = Default::default();
                        run_status = None;
                        status_detail.clear();
                        raw_context_detail = None;
                        last_run = None;
                        scroll_back = 0;
                        history_extended = false;
                        previous = None;
                        if let Some(i) = entries.iter().position(|e| target_in_tab(&e.target, tab))
                        {
                            selected = i;
                            generation += 1;
                            error_detail = None;
                            let target = entries[i].target.clone();
                            active = Some(target.clone());
                            let _ = work_tx.send(Work::Load(generation, target));
                        } else {
                            active = None;
                            lines = vec![
                                if tab == 0 {
                                    "No Super Agents"
                                } else {
                                    "No Channels"
                                }
                                .into(),
                            ];
                        }
                    }
                }
                if tab == 2 {
                    local.select_sessions();
                } else if tab == 3 {
                    local.select_machine();
                }
                continue;
            }
            if let Event::Key(k) = &event {
                if k.kind == KeyEventKind::Press && k.code == KeyCode::F(8) && tab < 2 {
                    transcript_state.toggle_all();
                    continue;
                }
                if k.kind == KeyEventKind::Press && k.code == KeyCode::F(7) {
                    screen.toggle_mouse().map_err(|e| e.to_string())?;
                    continue;
                }
                if k.kind == KeyEventKind::Press
                    && k.code == KeyCode::Char('c')
                    && k.modifiers.contains(KeyModifiers::CONTROL)
                {
                    break;
                }
            }
            if tab >= 2 {
                local.handle(&event);
                continue;
            }
            if let Event::Mouse(mouse) = &event {
                let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
                match mouse.kind {
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                        if mouse_send_enabled(
                            sending,
                            show_directory,
                            consent_mode,
                            active.as_ref(),
                            &input,
                        ) && action_rects[2].contains(pos) =>
                    {
                        event = Event::Key(crossterm::event::KeyEvent::new(
                            KeyCode::Enter,
                            KeyModifiers::NONE,
                        ));
                    }
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                        if !sending && !consent_mode && cloud_list_rect.contains(pos) =>
                    {
                        let area = crate::tui_style::panel("").inner(cloud_list_rect);
                        if area.contains(pos) {
                            let i = list_state.offset() + usize::from(mouse.row - area.y);
                            if let Some((index, _)) = entries
                                .iter()
                                .enumerate()
                                .filter(|(_, e)| target_in_tab(&e.target, cloud_tab))
                                .nth(i)
                            {
                                selected = index;
                                show_directory = true;
                                event = Event::Key(crossterm::event::KeyEvent::new(
                                    KeyCode::Enter,
                                    KeyModifiers::NONE,
                                ));
                            }
                        }
                    }
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                        if cloud_transcript_rect.contains(pos) && !consent_mode =>
                    {
                        let inner = cloud_transcript_rect;
                        if let Some(rendered) = cloud_cache.render(
                            &transcript_state,
                            cloud_transcript_rect.width,
                            crate::tui_conversation::theme_key(),
                        ) {
                            rendered.toggle_at(
                                cloud_scroll + usize::from(mouse.row - inner.y),
                                &mut transcript_state,
                            );
                        }
                        continue;
                    }
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                        if cloud_input_rect.contains(pos) && !consent_mode =>
                    {
                        show_directory = false;
                        cloud_composer_click(&input, &mut input_cursor, cloud_input_rect, pos);
                        continue;
                    }
                    crossterm::event::MouseEventKind::ScrollUp
                        if cloud_list_rect.contains(pos) && !consent_mode =>
                    {
                        show_directory = true;
                        event = Event::Key(crossterm::event::KeyEvent::new(
                            KeyCode::Up,
                            KeyModifiers::NONE,
                        ));
                    }
                    crossterm::event::MouseEventKind::ScrollDown
                        if cloud_list_rect.contains(pos) && !consent_mode =>
                    {
                        show_directory = true;
                        event = Event::Key(crossterm::event::KeyEvent::new(
                            KeyCode::Down,
                            KeyModifiers::NONE,
                        ));
                    }
                    crossterm::event::MouseEventKind::ScrollUp
                        if cloud_history_rect.contains(pos) =>
                    {
                        scroll_back = scroll_back.saturating_add(3);
                        continue;
                    }
                    crossterm::event::MouseEventKind::ScrollDown
                        if cloud_history_rect.contains(pos) =>
                    {
                        scroll_back = scroll_back.saturating_sub(3);
                        if returns_to_latest(scroll_back, history_extended) && !loading && !sending
                        {
                            if let Some(target) = active.clone() {
                                loading = true;
                                history_extended = false;
                                let _ = work_tx.send(Work::Load(generation, target));
                            }
                        }
                        continue;
                    }
                    _ => {
                        continue;
                    }
                }
            }
            if let Event::Paste(text) = event {
                let mut pasted = String::new();
                if let Err(error) = apply_paste(
                    &mut pasted,
                    &text,
                    !sending && !consent_mode && !show_directory,
                    &mut confirm_cancel,
                    &mut confirm_forget,
                ) {
                    lines.push(error.into());
                } else if !input_cursor.insert(&mut input, &pasted, MAX_DRAFT_BYTES) {
                    lines.push("Message exceeds 16384 bytes".into());
                }
                continue;
            }
            if let Event::Key(k) = event {
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    break;
                }
                if !(k.code == KeyCode::Char('d') && k.modifiers.contains(KeyModifiers::CONTROL)) {
                    confirm_cancel = false;
                }
                if !(k.code == KeyCode::Char('x') && k.modifiers.contains(KeyModifiers::CONTROL)) {
                    confirm_forget = false;
                }
                if consent_mode {
                    match k.code {
                        KeyCode::Esc => {
                            consent_mode = false;
                            editing_thread = false;
                            actions = consent_original.0;
                            consent_thread = consent_original.1.clone();
                            selected_model = consent_original.2.clone();
                        }
                        KeyCode::Enter => {
                            if actions[1..].iter().any(|x| *x) && consent_thread.trim().is_empty() {
                                lines.push("A target Thread ID is required".into());
                            } else {
                                consent_mode = false;
                                editing_thread = false;
                            }
                        }
                        KeyCode::Backspace if editing_thread => {
                            consent_thread.pop();
                        }
                        KeyCode::Char(c)
                            if editing_thread
                                && !c.is_control()
                                && !k
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            consent_thread.push(c)
                        }
                        KeyCode::Char('m') if model_writable && !agent_models.is_empty() => {
                            let next = selected_model
                                .as_ref()
                                .and_then(|id| {
                                    agent_models
                                        .iter()
                                        .position(|(candidate, _)| candidate == id)
                                })
                                .map_or(0, |i| i + 1);
                            selected_model = agent_models.get(next).map(|(id, _)| id.clone());
                        }
                        KeyCode::Char('t') => editing_thread = true,
                        KeyCode::Char(c @ '1'..='4') => {
                            let i = (c as u8 - b'1') as usize;
                            actions[i] = !actions[i];
                        }
                        _ => {}
                    }
                    continue;
                }
                if k.code == KeyCode::Tab {
                    show_directory = !show_directory;
                    continue;
                }
                if sending {
                    continue;
                }
                if show_directory {
                    match k.code {
                        KeyCode::Esc => show_directory = false,
                        KeyCode::Up if !sending => {
                            if let Some((i, _)) = entries
                                .iter()
                                .enumerate()
                                .take(selected)
                                .rev()
                                .find(|(_, e)| target_in_tab(&e.target, cloud_tab))
                            {
                                selected = i;
                            }
                        }
                        KeyCode::Down if !sending => {
                            if let Some((i, _)) = entries
                                .iter()
                                .enumerate()
                                .skip(selected.saturating_add(1))
                                .find(|(_, e)| target_in_tab(&e.target, cloud_tab))
                            {
                                selected = i;
                            }
                        }
                        KeyCode::Enter if !sending => {
                            if let Some(e) = entries.get(selected) {
                                if active.as_ref() != Some(&e.target) {
                                    if !draft_allows_switch(&input, &actions) {
                                        lines.push("Finish or clear the current draft before switching conversations".into());
                                        continue;
                                    }
                                    actions = [false; 4];
                                    consent_thread.clear();
                                    last_run = None;
                                }
                                active = Some(e.target.clone());
                                generation += 1;
                                error_detail = None;
                                previous = None;
                                history_extended = false;
                                scroll_back = 0;
                                older_pending = false;
                                cloud_messages = None;
                                transcript_state = Default::default();
                                context_usage = Default::default();
                                run_status = None;
                                status_detail.clear();
                                raw_context_detail = None;
                                lines = vec!["Loading…".into()];
                                loading = true;
                                show_directory = false;
                                let _ = work_tx.send(Work::Load(generation, e.target.clone()));
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                match k.code {
                    KeyCode::Char('d')
                        if k.modifiers.contains(KeyModifiers::CONTROL) && !sending =>
                    {
                        if let (Some(Target::Agent(channel)), Some(run)) =
                            (active.clone(), last_run.clone())
                        {
                            if cancelled_unknown.as_ref() == Some(&run) {
                                lines.push("Cancel outcome unknown; inspect run status".into());
                            } else if confirm_cancel {
                                confirm_cancel = false;
                                sending = true;
                                let _ = work_tx.send(Work::Cancel(generation, channel, run));
                            } else {
                                confirm_cancel = true;
                                lines.push("Press Ctrl-D again to cancel the current run".into());
                            }
                        }
                    }
                    KeyCode::Char('p')
                        if k.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(active, Some(Target::Agent(_))) =>
                    {
                        consent_original =
                            (actions, consent_thread.clone(), selected_model.clone());
                        consent_mode = true;
                        editing_thread = false;
                    }
                    KeyCode::Char('x')
                        if k.modifiers.contains(KeyModifiers::CONTROL) && !sending =>
                    {
                        if confirm_forget {
                            confirm_forget = false;
                            sending = true;
                            let _ = work_tx.send(Work::ForgetThread(generation));
                        } else {
                            sending = true;
                            let _ = work_tx.send(Work::InspectPending(generation));
                        }
                    }
                    KeyCode::Char('g')
                        if k.modifiers.contains(KeyModifiers::CONTROL) && !sending =>
                    {
                        sending = true;
                        let _ = work_tx.send(Work::Recover(generation));
                    }
                    KeyCode::PageUp => scroll_back = scroll_back.saturating_add(10),
                    KeyCode::PageDown => {
                        scroll_back = scroll_back.saturating_sub(10);
                        if returns_to_latest(scroll_back, history_extended) && !loading && !sending
                        {
                            if let Some(target) = active.clone() {
                                loading = true;
                                history_extended = false;
                                let _ = work_tx.send(Work::Load(generation, target));
                            }
                        }
                    }
                    KeyCode::End if end_goes_to_latest(k.modifiers, show_directory) => {
                        let needs_latest = history_extended;
                        scroll_back = 0;
                        if needs_latest && !loading && !sending {
                            if let Some(target) = active.clone() {
                                loading = true;
                                history_extended = false;
                                let _ = work_tx.send(Work::Load(generation, target));
                            }
                        }
                    }
                    KeyCode::End => input_cursor.move_end(&input),
                    KeyCode::Char('o')
                        if k.modifiers.contains(KeyModifiers::CONTROL) && !older_pending =>
                    {
                        if let (Some(target), Some(cursor)) = (active.clone(), previous.clone()) {
                            older_pending = true;
                            let _ = work_tx.send(Work::Older(generation, target, cursor));
                        }
                    }
                    KeyCode::Char('r')
                        if k.modifiers.contains(KeyModifiers::CONTROL) && !loading && !sending =>
                    {
                        if let Some(target) = active.clone() {
                            loading = true;
                            history_extended = false;
                            scroll_back = 0;
                            let _ = work_tx.send(Work::Load(generation, target));
                        }
                    }
                    KeyCode::Enter if is_newline_key(&k) => {
                        if !input_cursor.insert(&mut input, "\n", MAX_DRAFT_BYTES) {
                            lines.push("Message exceeds 16384 bytes".into());
                        }
                    }
                    KeyCode::Enter
                        if k.modifiers.is_empty() && !input.trim().is_empty() && !sending =>
                    {
                        if let Some(target) = active.clone() {
                            if !matches!(target, Target::Node(_) | Target::Session(_, _)) {
                                sending = true;
                                let names = [
                                    "create_thread",
                                    "create_task",
                                    "publish_message",
                                    "dispatch_task",
                                ];
                                let selected_actions: Vec<_> = names
                                    .iter()
                                    .zip(actions)
                                    .filter_map(|(name, on)| on.then_some(*name))
                                    .collect();
                                let consent = if selected_actions.is_empty() {
                                    None
                                } else {
                                    Some(
                                        json!({"actions":selected_actions,"threadIds": if consent_thread.trim().is_empty(){Vec::<String>::new()}else{vec![consent_thread.trim().to_owned()]}}),
                                    )
                                };
                                let _ = work_tx.send(Work::Send(
                                    generation,
                                    target,
                                    input.clone(),
                                    consent,
                                    selected_model.clone(),
                                ));
                            }
                        }
                    }
                    KeyCode::Backspace => input_cursor.backspace(&mut input),
                    KeyCode::Delete => input_cursor.delete(&mut input),
                    KeyCode::Left => input_cursor.move_left(&input),
                    KeyCode::Right => input_cursor.move_right(&input),
                    KeyCode::Home => input_cursor.move_home(&input),
                    KeyCode::Char(c)
                        if !k
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && !c.is_control() =>
                    {
                        if !input_cursor.insert(&mut input, &c.to_string(), MAX_DRAFT_BYTES) {
                            lines.push("Message exceeds 16384 bytes".into());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    drop(terminal);
    drop(screen);
    if let Some(mut handle) = auth.take() {
        handle.shutdown()?;
    }
    Ok(())
}
pub fn run(args: Vec<String>) -> std::process::ExitCode {
    match execute(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pharos tui: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
fn config_root() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or("APPDATA is not set")?
        .join("Pharos")
        .join("tui");
    #[cfg(target_os = "macos")]
    let root = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(v) => PathBuf::from(v).join("pharos/tui"),
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join("Library/Application Support/Pharos/tui"),
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let root = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(v) => PathBuf::from(v).join("pharos/tui"),
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".config/pharos/tui"),
    };
    if !root.is_absolute() {
        return Err("User configuration directory must be absolute".into());
    }
    Ok(root)
}
fn default_session_path(root: &std::path::Path, base: &Url, origin: &Url) -> PathBuf {
    let scope =
        serde_json::to_vec(&[base.as_str(), origin.as_str()]).expect("URL strings serialize");
    root.join(format!(
        "session-{}.json",
        hex::encode(Sha256::digest(scope))
    ))
}
#[cfg(test)]
fn parse_tenants(value: &Value) -> Result<Vec<String>, String> {
    let list = value["tenants"]
        .as_array()
        .ok_or("Invalid workspace list")?;
    list.iter()
        .map(|v| field(v, "tenantId").map(str::to_owned))
        .collect()
}
#[cfg(test)]
fn choose_tenant(list: &[String], input: &str) -> Result<String, String> {
    if list.len() == 1 {
        return Ok(list[0].clone());
    }
    let n: usize = input
        .trim()
        .parse()
        .map_err(|_| "Invalid workspace selection")?;
    list.get(n.checked_sub(1).ok_or("Invalid workspace selection")?)
        .cloned()
        .ok_or_else(|| "Invalid workspace selection".into())
}
fn execute(args: Vec<String>) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "pharos tui [--base-url URL] [--origin ORIGIN] [--cookie-file ABS] [--tenant ID] [--theme mocha|latte|frappe|macchiato|nord|terminal]"
        );
        return Ok(());
    }
    let mut opts = std::collections::HashMap::new();
    let mut it = args.into_iter();
    while let Some(k) = it.next() {
        if ![
            "--base-url",
            "--origin",
            "--cookie-file",
            "--tenant",
            "--theme",
        ]
        .contains(&k.as_str())
            || opts.contains_key(&k)
        {
            return Err("invalid option".into());
        }
        let v = it
            .next()
            .filter(|v| !v.starts_with("--") && !v.trim().is_empty())
            .ok_or("missing option value")?;
        opts.insert(k, v);
    }
    let settings = crate::tui_settings::Settings::new(
        config_root()?.join("settings.json"),
        opts.get("--theme").map(String::as_str),
    )?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("pharos tui needs an interactive terminal".into());
    }
    let base = crate::tenant_commands::validated_url(
        opts.get("--base-url")
            .map(String::as_str)
            .unwrap_or("https://pharos.constpi.com"),
        false,
    )?;
    let origin = crate::tenant_commands::validated_url(
        opts.get("--origin")
            .map(String::as_str)
            .unwrap_or(base.as_str()),
        true,
    )?;
    let file = if let Some(path) = opts.get("--cookie-file") {
        PathBuf::from(path)
    } else {
        let root = config_root()?;
        default_session_path(&root, &base, &origin)
    };
    if !file.is_absolute() {
        return Err("cookie file must be absolute".into());
    }
    run_ui(
        base,
        origin,
        file,
        opts.get("--tenant").cloned(),
        !opts.contains_key("--cookie-file"),
        settings,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn history_overlap_deduplicates_only_real_ids_and_keeps_newest_projection() {
        let mut messages = vec![
            serde_json::json!({"id":"a","body":"old"}),
            serde_json::json!({"body":"one"}),
            serde_json::json!({"id":"a","body":"new"}),
            serde_json::json!({"body":"two"}),
        ];
        super::dedup_message_ids(&mut messages);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["body"], "new");
        assert_eq!(messages[0]["body"], "one");
        assert_eq!(messages[2]["body"], "two");
    }

    #[test]
    fn end_in_editor_moves_within_line_without_switching_history() {
        let text = "你好世界\n第二行";
        let mut cursor = crate::tui_input::EditorCursor::default();
        cursor.set_byte(text, 3);
        assert!(!super::end_goes_to_latest(
            crossterm::event::KeyModifiers::NONE,
            false
        ));
        cursor.move_end(text);
        assert_eq!(cursor.byte(text), "你好世界".len());
        assert!(super::end_goes_to_latest(
            crossterm::event::KeyModifiers::CONTROL,
            false
        ));
        assert!(super::end_goes_to_latest(
            crossterm::event::KeyModifiers::NONE,
            true
        ));
    }

    #[test]
    fn cloud_composer_click_uses_rendered_text_rows_including_last() {
        use ratatui::layout::{Position, Rect};
        let area = Rect::new(10, 4, 14, 5);
        let inner = super::cloud_composer_inner(area);
        assert_eq!(inner.y, 5);
        let mut text = "你好\n世界\n再见".to_owned();
        let mut cursor = crate::tui_input::EditorCursor::default();
        assert!(super::cloud_composer_click(
            &text,
            &mut cursor,
            area,
            Position::new(inner.x + 2, inner.y + 2)
        ));
        assert!(cursor.insert(&mut text, "美", 16384));
        assert_eq!(text, "你好\n世界\n再美见");
        assert!(!super::cloud_composer_click(
            &text,
            &mut cursor,
            area,
            Position::new(inner.x, inner.bottom())
        ));
    }
    #[test]
    fn details_modal_consumes_click_and_closes_only_on_escape() {
        use crossterm::event::{
            Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };
        let mut open = true;
        let click = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        assert!(super::details_consumes(&click, &mut open));
        assert!(open);
        assert!(super::details_consumes(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &mut open
        ));
        assert!(!open);
        assert!(!super::details_consumes(&click, &mut open));
    }

    #[test]
    fn cloud_scroll_keeps_global_offset_beyond_terminal_u16() {
        assert_eq!(super::transcript_scroll(140_000, 30, 0), 139_970);
        assert_eq!(super::transcript_scroll(140_000, 30, 70_000), 69_970);
        assert_eq!(super::transcript_scroll(140_000, 30, usize::MAX), 0);
    }

    #[test]
    fn accepted_run_survives_empty_and_previous_projection_and_retries_are_bounded() {
        assert!(!super::reconcile_run_projection(Some("new"), None));
        assert!(!super::reconcile_run_projection(Some("new"), Some("old")));
        assert!(super::reconcile_run_projection(Some("new"), Some("new")));
        assert!(super::reconcile_run_projection(None, Some("old")));
        assert_eq!(
            (0..4).map(super::retry_delay).collect::<Vec<_>>(),
            vec![
                Some(std::time::Duration::from_secs(1)),
                Some(std::time::Duration::from_secs(2)),
                Some(std::time::Duration::from_secs(4)),
                None
            ]
        );
    }
    #[test]
    fn cloud_mouse_cursor_inserts_inside_chinese_draft() {
        let mut text = "你好世界".to_string();
        let mut cursor = crate::tui_input::EditorCursor::default();
        let layout = crate::tui_input::layout(&text, 20, &cursor);
        let clicked = layout.byte_at(4, 0, layout.visible_start(2));
        cursor.set_byte(&text, clicked);
        assert!(cursor.insert(&mut text, "美丽", 16384));
        assert_eq!(text, "你好美丽世界");
    }

    #[test]
    fn history_errors_keep_loaded_messages_only_for_ordinary_failures() {
        assert!(super::keeps_messages_on_history_error(
            true,
            "HTTP 503: busy"
        ));
        assert!(super::keeps_messages_on_history_error(
            true,
            "HTTP transport failed (timeout)"
        ));
        assert!(!super::keeps_messages_on_history_error(
            true,
            "HTTP 403: forbidden"
        ));
        assert!(!super::keeps_messages_on_history_error(true, "HTTP 404"));
        assert!(!super::keeps_messages_on_history_error(
            false,
            "HTTP 503: busy"
        ));
    }
    #[test]
    fn ordinary_history_failure_keeps_state_that_revocation_clears() {
        let mut messages = Some(vec![serde_json::json!({"id":"m","body":"secret"})]);
        let mut context = crate::tui_context::ContextUsage::from_superagent(
            &serde_json::json!({"lastUsage":{"usage":{"inputTokens":10}},"contextWindow":100}),
        );
        assert!(context.ratio().is_some());
        let mut run_status = Some("running".to_string());
        let mut status_detail = vec!["detail".to_string()];
        let mut raw_context_detail = Some("raw context".to_string());
        let mut last_run = Some("run-1".to_string());
        let mut previous = Some("cursor".to_string());
        let mut extended = true;
        let mut scroll_back = 7usize;
        let mut partial = Some((1u64, "half".to_string()));
        let mut live_target = Some(crate::tui_stream::StreamTarget {
            generation: 3,
            tenant: "t".into(),
            channel: "c".into(),
            run: "r".into(),
        });
        let mut attempted = live_target.clone();

        // A transport failure keeps every piece of that state on screen.
        assert!(super::keeps_messages_on_history_error(
            messages.is_some(),
            "HTTP 503: busy"
        ));
        assert!(messages.is_some() && raw_context_detail.is_some() && previous.is_some());

        // A revoked Session clears text, context details, cursor and follow state.
        assert!(!super::keeps_messages_on_history_error(
            messages.is_some(),
            "HTTP 403: forbidden"
        ));
        super::clear_cloud_history_state(
            &mut messages,
            &mut context,
            &mut run_status,
            &mut status_detail,
            &mut raw_context_detail,
            &mut last_run,
            &mut previous,
            &mut extended,
            &mut scroll_back,
            &mut partial,
            &mut live_target,
            &mut attempted,
        );
        assert!(messages.is_none());
        assert!(context.ratio().is_none());
        assert!(run_status.is_none());
        assert!(status_detail.is_empty());
        assert!(raw_context_detail.is_none());
        assert!(last_run.is_none());
        assert!(previous.is_none());
        assert!(!extended);
        assert_eq!(scroll_back, 0);
        assert!(partial.is_none());
        assert!(live_target.is_none());
        assert!(attempted.is_none());
    }
    #[test]
    fn repeated_history_failure_keeps_one_short_notice() {
        let mut lines = Vec::new();
        super::push_cloud_notice(&mut lines, "Refresh failed · showing last messages");
        super::push_cloud_notice(&mut lines, "Refresh failed · showing last messages");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], "Refresh failed · showing last messages");
    }
    #[test]
    fn polling_follows_the_visible_cloud_page_and_pauses_behind_overlays() {
        let channel = Target::Channel("c".into());
        let thread = Target::Thread("c".into(), "t".into());
        let agent = Target::Agent("c".into());
        // The page that owns the target is visible and signed in.
        assert!(super::should_auto_refresh(
            Some(&channel),
            1,
            true,
            false,
            0,
            false,
            None
        ));
        assert!(super::should_auto_refresh(
            Some(&thread),
            1,
            true,
            false,
            0,
            false,
            None
        ));
        assert!(super::should_auto_refresh(
            Some(&agent),
            0,
            true,
            false,
            0,
            false,
            Some("running")
        ));
        // A finished Agent run keeps its ordinary 5 s poll off.
        assert!(!super::should_auto_refresh(
            Some(&agent),
            0,
            true,
            false,
            0,
            false,
            Some("completed")
        ));
        // Leaving the page pauses the reads: local tabs and the other cloud tab.
        assert!(!super::should_auto_refresh(
            Some(&channel),
            2,
            true,
            false,
            0,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&channel),
            3,
            true,
            false,
            0,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&channel),
            0,
            true,
            false,
            0,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&agent),
            1,
            true,
            false,
            0,
            false,
            Some("running")
        ));
        // Overlays, signed-out state, scrolled-back and older-page readers.
        assert!(!super::should_auto_refresh(
            Some(&channel),
            1,
            false,
            false,
            0,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&channel),
            1,
            true,
            true,
            0,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&channel),
            1,
            true,
            false,
            3,
            false,
            None
        ));
        assert!(!super::should_auto_refresh(
            Some(&channel),
            1,
            true,
            false,
            0,
            true,
            None
        ));
        assert!(!super::should_auto_refresh(
            None, 1, true, false, 0, false, None
        ));
    }
    #[test]
    fn thread_refresh_keeps_the_highlighted_entry() {
        let thread = |id: &str| Entry {
            title: id.into(),
            target: Target::Thread("c".into(), id.into()),
        };
        let mut entries = vec![
            Entry {
                title: "chan".into(),
                target: Target::Channel("c".into()),
            },
            thread("t1"),
            Entry {
                title: "agent".into(),
                target: Target::Agent("a".into()),
            },
        ];
        let mut selected = 2;
        super::splice_threads(
            &mut entries,
            "c",
            vec![thread("t1"), thread("t2")],
            &mut selected,
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[selected].target, Target::Agent("a".into()));
    }
    #[test]
    fn thread_refresh_for_a_missing_channel_is_ignored() {
        let mut entries = vec![Entry {
            title: "agent".into(),
            target: Target::Agent("a".into()),
        }];
        let mut selected = 0;
        super::splice_threads(&mut entries, "gone", Vec::new(), &mut selected);
        assert_eq!(entries.len(), 1);
        assert_eq!(selected, 0);
    }
    #[test]
    fn reaching_the_bottom_of_older_pages_returns_to_live_follow() {
        assert!(super::returns_to_latest(0, true));
        assert!(!super::returns_to_latest(1, true));
        assert!(!super::returns_to_latest(0, false));
    }
    #[test]
    fn image_policy_respects_terminal_and_no_color() {
        assert!(super::image_policy(true, false, Some("xterm-256color")));
        assert!(!super::image_policy(false, false, Some("xterm-256color")));
        assert!(!super::image_policy(true, true, Some("xterm-256color")));
        assert!(!super::image_policy(true, false, Some("dumb")));
        assert!(!super::image_policy(true, false, None));
    }
    use super::*;
    #[test]
    fn login_modal_keeps_workspace_mouse_rows_aligned_after_scroll() {
        use ratatui::{backend::TestBackend, layout::Position};
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let workspaces: Vec<_> = (0..30).map(|i| format!("workspace-{i}")).collect();
        let mut state = ListState::default();
        let mut layout = LoginLayout::default();
        terminal
            .draw(|frame| {
                layout = draw_login(frame, &[], &workspaces, 29, &mut state, false, false);
            })
            .unwrap();
        assert!(state.offset() > 0);
        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer[(layout.workspaces.x + 2, layout.workspaces.y)].symbol(),
            "w"
        );
        let first = &workspaces[state.offset()];
        let displayed: String = (0..first.len())
            .map(|x| buffer[(layout.workspaces.x + 2 + x as u16, layout.workspaces.y)].symbol())
            .collect();
        assert_eq!(&displayed, first);
        assert!(
            !layout
                .workspaces
                .contains(Position::new(layout.workspaces.x, layout.workspaces.y - 1))
        );
        assert!(!layout.workspaces.intersects(layout.cancel));
    }
    #[test]
    fn login_modal_fits_narrow_terminal_and_offers_explicit_browser_or_retry() {
        use ratatui::backend::TestBackend;
        for (width, height) in [(0, 0), (1, 1), (12, 4), (40, 12), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut state = ListState::default();
            let mut layout = LoginLayout::default();
            terminal
                .draw(|frame| {
                    layout = draw_login(
                        frame,
                        &["Code: TEST".into()],
                        &[],
                        0,
                        &mut state,
                        true,
                        false,
                    );
                })
                .unwrap();
            for rect in [layout.primary, layout.cancel, layout.workspaces] {
                assert!(rect.right() <= width && rect.bottom() <= height);
            }
        }
        for (ready, retry, expected, absent) in [
            (true, false, "[Open browser]", "[Retry]"),
            (false, true, "[Retry]", "[Open browser]"),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|frame| {
                    draw_login(frame, &[], &[], 0, &mut ListState::default(), ready, retry);
                })
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains(expected) && text.contains("[Cancel]"));
            assert!(!text.contains(absent));
        }
    }
    fn read_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
        use std::io::Read;
        let mut data = Vec::new();
        let mut b = [0; 1024];
        loop {
            let n = stream.read(&mut b).unwrap();
            assert!(n > 0);
            data.extend_from_slice(&b[..n]);
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&data[..end]).to_lowercase();
                let len = header
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if data.len() >= end + 4 + len {
                    return data;
                }
            }
        }
    }
    #[test]
    fn function_navigation_does_not_consume_text_or_released_keys() {
        use crossterm::event::KeyEvent;
        for number in 1..=4 {
            assert_eq!(
                navigation_tab(&Event::Key(KeyEvent::new(
                    KeyCode::F(number),
                    KeyModifiers::NONE
                ))),
                Some(usize::from(number - 1))
            );
        }
        assert_eq!(
            navigation_tab(&Event::Key(KeyEvent::new(
                KeyCode::Char('1'),
                KeyModifiers::NONE
            ))),
            None
        );
        assert_eq!(
            navigation_tab(&Event::Key(KeyEvent::new(
                KeyCode::Char('4'),
                KeyModifiers::ALT
            ))),
            Some(3)
        );
        assert_eq!(
            navigation_tab(&Event::Key(KeyEvent::new_with_kind(
                KeyCode::F(1),
                KeyModifiers::NONE,
                KeyEventKind::Release
            ))),
            None
        );
        assert_eq!(
            navigation_tab(&Event::Key(KeyEvent::new(
                KeyCode::F(5),
                KeyModifiers::NONE
            ))),
            None
        );
    }
    #[test]
    fn help_overlay_displays_tab_specific_bindings() {
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw_help(frame, 0, 0)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Ctrl-P"));
        assert!(text.contains("F6 / ?  Help"));
        terminal.draw(|frame| draw_help(frame, 3, 0)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("n  Machines"));
        assert!(!text.contains("Ctrl-P"));
    }
    fn directory_response(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> Result<Vec<Entry>, String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for (resource, status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                assert!(
                    String::from_utf8_lossy(&request)
                        .starts_with(&format!("GET /api/v1/tenants/tenant/{resource} "))
                );
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let base = Url::parse(&format!("http://{address}/")).unwrap();
        let result = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "person".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            pending: dir.path().join("pending"),
        }
        .directory();
        server.join().unwrap();
        result
    }
    #[test]
    fn cloud_composer_uses_shared_insets_and_keeps_caret_on_text_row() {
        use ratatui::layout::{Position, Rect};
        for (width, height) in [(24, 3), (80, 5)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height + 3))
                    .unwrap();
            let history = Rect::new(0, 0, width, 3);
            let composer = Rect::new(0, 3, width, height);
            let (rows, col) =
                crate::tui_input::draft_lines("Hi中", usize::from(width.saturating_sub(2)));
            terminal
                .draw(|frame| {
                    let block = cloud_input_panel("Message");
                    let inner = block.inner(composer);
                    assert_eq!(
                        inner.x,
                        crate::tui_layout::object_title("Conversation")
                            .inner(history)
                            .x
                    );
                    assert_eq!(
                        inner.width,
                        crate::tui_layout::object_title("Conversation")
                            .inner(history)
                            .width
                    );
                    assert_eq!(inner.y, composer.y + 1);
                    let caret = crate::tui_input::end_cursor(inner, rows.len(), col).unwrap();
                    assert_eq!(caret, Position::new(inner.x + 4, inner.y));
                    frame.render_widget(Paragraph::new(rows.join("\n")).block(block), composer);
                    frame.set_cursor_position(caret);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(1, 4)].symbol(), "H");
            assert_eq!(buffer[(2, 4)].symbol(), "i");
            assert_eq!(buffer[(0, 4)].symbol(), " ");
            assert_eq!(buffer[(width - 1, 4)].symbol(), " ");
        }
    }

    #[test]
    fn cloud_errors_keep_diagnostics_out_of_main_view() {
        let mut lines = Vec::new();
        let mut detail = None;
        record_cloud_error(&mut lines, &mut detail, "HTTP 401".into(), false);
        assert_eq!(lines, vec!["Sign-in required · F9 Details"]);
        assert_eq!(detail.as_deref(), Some("HTTP 401"));
        record_cloud_error(&mut lines, &mut detail, "HTTP 500".into(), true);
        assert_eq!(
            lines,
            vec!["Result unknown · check before retrying · F9 Details"]
        );
    }

    #[test]
    fn agent_uses_latest_available_run_and_keeps_messages_when_status_fails() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for (path, status, body) in [
                (
                    "/superagent/messages?",
                    "200 OK",
                    r#"{"messages":[{"role":"assistant","body":"answer","runId":"run-1"},{"role":"user","body":"next","runId":null}],"previousCursor":null}"#,
                ),
                (
                    "/superagent/runs/run-1",
                    "200 OK",
                    r#"{"status":"running"}"#,
                ),
                ("/superagent/status", "503 Service Unavailable", "{}"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                assert!(
                    String::from_utf8_lossy(&request)
                        .lines()
                        .next()
                        .unwrap()
                        .contains(path)
                );
                write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let base = Url::parse(&format!("http://{address}/")).unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "person".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            pending: dir.path().join("pending"),
        };
        let page = client
            .messages(&Target::Agent("channel".into()), None)
            .unwrap();
        server.join().unwrap();
        assert_eq!(page.messages[0]["body"], "answer");
        assert_eq!(page.messages[1]["body"], "next");
        assert_eq!(page.run.as_deref(), Some("run-1"));
        assert_eq!(page.run_status.as_deref(), Some("running"));
        assert_eq!(page.context.ratio(), None);
    }
    #[test]
    fn polling_uses_separate_run_status() {
        assert!(should_poll_run(Some("running")));
        assert!(should_poll_run(Some("blocked")));
        assert!(!should_poll_run(Some("completed")));
        assert!(!should_poll_run(None));
    }
    #[test]
    fn channel_and_thread_labels_are_decorated_once() {
        let channel = super::Entry {
            title: "General".into(),
            target: super::Target::Channel("c".into()),
        };
        let thread = super::Entry {
            title: "Fix".into(),
            target: super::Target::Thread("c".into(), "t".into()),
        };
        assert_eq!(super::cloud_sidebar_label(&channel), "# General");
        assert_eq!(super::cloud_entry_title(&channel), "Channel: General");
        assert_eq!(super::cloud_sidebar_label(&thread), "↳ Fix");
        assert_eq!(super::cloud_entry_title(&thread), "Thread: Fix");
    }
    #[test]
    fn agent_settings_outside_click_cancels_without_targeting_underlying_view() {
        use ratatui::layout::{Position, Rect};
        let modal = Rect::new(10, 4, 30, 11);
        let mut controls = [Rect::default(); 7];
        controls[0] = Rect::new(11, 5, 28, 1);
        controls[5] = Rect::new(11, 10, 28, 1);
        controls[6] = Rect::new(11, 11, 28, 1);
        assert_eq!(
            super::agent_settings_click(Position::new(0, 0), modal, &controls),
            super::AgentSettingsClick::Cancel
        );
        assert_eq!(
            super::agent_settings_click(Position::new(12, 5), modal, &controls),
            super::AgentSettingsClick::Action(crossterm::event::KeyCode::Char('1'))
        );
        assert_eq!(
            super::agent_settings_click(Position::new(12, 10), modal, &controls),
            super::AgentSettingsClick::Action(crossterm::event::KeyCode::Enter)
        );
        assert_eq!(
            super::agent_settings_click(Position::new(12, 11), modal, &controls),
            super::AgentSettingsClick::Action(crossterm::event::KeyCode::Esc)
        );
    }
    #[test]
    fn cloud_thinking_row_is_pinned_outside_scroll_and_title_gap() {
        for (width, height) in [(80, 24), (120, 40), (158, 48)] {
            let area = ratatui::layout::Rect::new(25, 3, width - 26, height - 8);
            let inner = crate::tui_layout::object_title_inner(area);
            let (body, status) = super::cloud_transcript_areas(area, true);
            let status = status.unwrap();
            assert_eq!(body.y, inner.y);
            assert!(body.y >= area.y + 2);
            assert_eq!(body.bottom(), status.y);
            assert_eq!(status.bottom(), inner.bottom());
            let (plain, no_status) = super::cloud_transcript_areas(area, false);
            assert_eq!(plain, inner);
            assert!(no_status.is_none());
        }
    }
    #[test]
    fn context_details_preserve_observation_and_compaction() {
        let status = json!({"lastUsage":{"observedAtMs":123},"compactionState":"complete"});
        let raw = observed_timestamp(&status).unwrap();
        assert_eq!(raw, "1970-01-01T00:00:00.123Z");
        assert_eq!(
            context_details(&status),
            [
                format!("Observed: {}", crate::tui_status::relative_time(Some(&raw))),
                "Compaction: complete".to_owned(),
            ]
        );
        assert_eq!(
            context_details(&json!({})),
            ["Observed: —", "Compaction: —"]
        );
    }
    #[test]
    fn stale_thread_reply_does_not_replace_another_conversation() {
        let active = Target::Channel("b".into());
        assert!(!thread_reply_matches(4, 5, "b", Some(&active)));
        assert!(!thread_reply_matches(5, 5, "a", Some(&active)));
        assert!(thread_reply_matches(5, 5, "b", Some(&active)));
    }
    #[test]
    fn mouse_actions_respect_send_target_and_modal_state() {
        let agent = Target::Agent("channel".into());
        assert!(mouse_send_enabled(
            false,
            false,
            false,
            Some(&agent),
            "hello"
        ));
        assert!(!mouse_send_enabled(
            true,
            false,
            false,
            Some(&agent),
            "hello"
        ));
        assert!(!mouse_send_enabled(
            false,
            true,
            false,
            Some(&agent),
            "hello"
        ));
        assert!(!mouse_send_enabled(
            false,
            false,
            true,
            Some(&agent),
            "hello"
        ));
        assert!(!mouse_send_enabled(
            false,
            false,
            false,
            Some(&Target::Node("n".into())),
            "hello"
        ));
        assert!(!mouse_send_enabled(false, false, false, Some(&agent), "  "));
        assert_eq!(mouse_consent_key(2), Some(KeyCode::Char('3')));
        assert_eq!(mouse_consent_key(5), Some(KeyCode::Enter));
        assert_eq!(mouse_consent_key(6), Some(KeyCode::Esc));
        assert_eq!(mouse_consent_key(7), None);
    }
    #[test]
    fn switching_context_requires_finishing_draft_and_permissions() {
        assert!(draft_allows_switch("", &[false; 4]));
        assert!(!draft_allows_switch("draft", &[false; 4]));
        assert!(!draft_allows_switch("", &[false, true, false, false]));
    }
    #[test]
    fn directory_without_superagent_still_lists_channels_and_nodes() {
        let entries = directory_response(vec![
            ("superagents", "404 Not Found", ""),
            (
                "channels",
                "200 OK",
                r#"{"channels":[{"id":"channel","name":"Local"}]}"#,
            ),
            (
                "nodes",
                "200 OK",
                r#"{"nodes":[{"nodeId":"node","displayName":"Machine"}]}"#,
            ),
        ])
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].target, Target::Channel("channel".into()));
        assert_eq!(entries[1].target, Target::Node("node".into()));
    }
    #[test]
    fn directory_does_not_hide_auth_failures_or_missing_required_routes() {
        for (status, body) in [
            ("401 Unauthorized", ""),
            ("403 Forbidden", ""),
            ("500 Internal Server Error", ""),
            ("200 OK", "broken json"),
            ("200 OK", "{}"),
        ] {
            assert!(directory_response(vec![("superagents", status, body)]).is_err());
        }
        assert_eq!(
            directory_response(vec![
                ("superagents", "404 Not Found", ""),
                ("channels", "404 Not Found", ""),
            ])
            .unwrap_err(),
            "HTTP 404"
        );
    }
    #[test]
    fn retry_reuses_request_key_and_rejects_different_message() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pending");
        let scope = json!({"tenant":"one","digest":"first"});
        let first = reserve_pending(&file, &scope).unwrap();
        assert_eq!(first, reserve_pending(&file, &scope).unwrap());
        assert!(reserve_pending(&file, &json!({"tenant":"one","digest":"other"})).is_err());
        let saved = std::fs::read_to_string(file).unwrap();
        assert!(!saved.contains("message text"));
    }
    #[test]
    fn terminal_control_sequences_are_removed() {
        assert_eq!(safe_text("hi\x1b[2J\nthere"), "hi[2J\nthere");
    }
    #[test]
    fn uncertain_response_retries_with_same_key() {
        use std::{io::Write, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut keys = Vec::new();
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let data = read_request(&mut stream);
                let header = String::from_utf8_lossy(&data).to_lowercase();
                keys.push(
                    header
                        .lines()
                        .find(|line| line.starts_with("idempotency-key:"))
                        .unwrap()
                        .to_string(),
                );
                let body = if i == 0 {
                    "{}"
                } else {
                    r#"{"status":"accepted","runId":"run-1"}"#
                };
                let code = if i == 0 { "503 Unavailable" } else { "200 OK" };
                write!(stream,"HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
            keys
        });
        let dir = tempfile::tempdir().unwrap();
        let base = Url::parse(&format!("http://{address}/")).unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "test-principal".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            pending: dir.path().join("pending"),
        };
        let target = Target::Agent("channel".into());
        assert!(client.send(&target, "hello", None).is_err());
        assert!(client.pending.exists());
        assert!(client.send(&target, "different", None).is_err());
        client.send(&target, "hello", None).unwrap();
        assert!(!client.pending.exists());
        let keys = server.join().unwrap();
        assert_eq!(keys[0], keys[1]);
    }
    #[test]
    fn private_state_lock_prevents_second_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let first = pharos_platform::create_private_file(&path).unwrap();
        first.try_lock().unwrap();
        let second = pharos_platform::open_private_file(&path).unwrap();
        assert!(second.try_lock().is_err());
        drop(first);
        assert!(second.try_lock().is_ok());
    }
    #[test]
    fn send_preserves_selected_model_and_accepted_run_id() {
        use std::{io::Write, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            let request = String::from_utf8(request).unwrap();
            assert!(request.contains("\"modelSelection\":\"opaque-id\""));
            let body = r#"{"status":"accepted","runId":"run-new"}"#;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "person".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            pending: dir.path().join("pending"),
        };
        let run = client
            .send_with_model(
                &Target::Agent("channel".into()),
                "hello",
                None,
                Some("opaque-id".into()),
            )
            .unwrap();
        assert_eq!(run.as_deref(), Some("run-new"));
        assert!(!client.pending.exists());
        server.join().unwrap();
    }
    #[test]
    fn explicit_rejection_clears_the_pending_request() {
        use std::{io::Write, net::TcpListener};
        for (status, body) in [
            ("403 Forbidden", r#"{"error":{"code":"notAccepted"}}"#),
            ("503 Unavailable", r#"{"error":{"code":"notAccepted"}}"#),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_request(&mut stream);
                write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            });
            let dir = tempfile::tempdir().unwrap();
            let base = Url::parse(&format!("http://{address}/")).unwrap();
            let client = Client {
                base: base.clone(),
                origin: base,
                cookie: "synthetic".into(),
                principal: "test-principal".into(),
                tenant: "tenant".into(),
                agent: ureq::AgentBuilder::new()
                    .redirects(0)
                    .timeout(Duration::from_secs(3))
                    .build(),
                pending: dir.path().join("pending"),
            };
            assert!(
                client
                    .send(&Target::Agent("channel".into()), "hello", None)
                    .unwrap_err()
                    .contains("not accepted")
            );
            assert!(!client.pending.exists());
            server.join().unwrap();
        }
    }
    #[test]
    fn recovery_rejects_another_principal_before_any_request() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("pending");
        let base = Url::parse("http://127.0.0.1:12345/").unwrap();
        let scope = json!({"base":base.as_str(),"origin":base.as_str(),"tenant":"tenant","principal":"first","target":Target::Thread("c".into(),"t".into()),"digest":"x"});
        reserve_pending(&pending, &scope).unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "second".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new().build(),
            pending,
        };
        assert!(client.recover().is_err());
        assert!(client.forget_pending_after_inspection().is_err());
        assert!(client.pending.exists());
    }
    #[test]
    fn pending_scope_rejects_changed_public_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending");
        let a = json!({"body":"same","consent":{"actions":["create_thread"],"threadIds":[]}});
        let b =
            json!({"body":"same","consent":{"actions":["publish_message"],"threadIds":["thread"]}});
        let scope = |v: &Value| json!({"digest":hex::encode(Sha256::digest(serde_json::to_vec(v).unwrap()))});
        reserve_pending(&path, &scope(&a)).unwrap();
        assert!(reserve_pending(&path, &scope(&b)).is_err());
    }
    #[test]
    fn ambiguous_client_error_keeps_pending_key() {
        use std::{io::Write, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_request(&mut stream);
            let body = r#"{"error":{"code":"timeout"}}"#;
            write!(stream,"HTTP/1.1 408 Timeout\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let base = Url::parse(&format!("http://{address}/")).unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "person".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
            pending: dir.path().join("pending"),
        };
        assert!(
            client
                .send(&Target::Agent("channel".into()), "hello", None)
                .unwrap_err()
                .contains("unconfirmed")
        );
        assert!(client.pending.exists());
        server.join().unwrap();
    }
    #[test]
    fn cjk_and_emoji_bottom_visible_in_narrow_terminal() {
        use ratatui::{backend::TestBackend, layout::Rect};
        let text = "开始中文文字和🌟 emoji 自动换行测试
还有更多内容
THE-END";
        let paragraph = Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(ratatui::widgets::Borders::ALL));
        let width = 12;
        let height = 5;
        let count = paragraph.line_count(width - 2).saturating_sub(2);
        let scroll = count.saturating_sub((height - 2) as usize) as u16;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(
                    paragraph.scroll((scroll, 0)),
                    Rect::new(0, 0, width, height),
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("THE-END"), "{rendered}");
    }
    #[test]
    fn inspecting_pending_never_clears_and_explicit_forget_does() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("pending");
        let base = Url::parse("http://127.0.0.1:12345/").unwrap();
        let scope = json!({"base":base.as_str(),"origin":base.as_str(),"tenant":"tenant","principal":"first","target":Target::Channel("channel-id".into()),"digest":"x"});
        reserve_pending(&pending, &scope).unwrap();
        let client = Client {
            base: base.clone(),
            origin: base,
            cookie: "synthetic".into(),
            principal: "first".into(),
            tenant: "tenant".into(),
            agent: ureq::AgentBuilder::new().build(),
            pending,
        };
        let description = client.pending_description().unwrap();
        assert!(
            description.contains("channel-id")
                && description.contains("first")
                && description.contains("delivery unknown")
        );
        assert!(client.pending.exists());
        client.forget_pending_after_inspection().unwrap();
        assert!(!client.pending.exists());
    }
    #[test]
    fn sessions_are_scoped_by_server_and_origin() {
        let root = std::path::Path::new("/config");
        let a = Url::parse("https://one.example/").unwrap();
        let b = Url::parse("https://two.example/").unwrap();
        assert_eq!(
            default_session_path(root, &a, &a),
            default_session_path(root, &a, &a)
        );
        assert_ne!(
            default_session_path(root, &a, &a),
            default_session_path(root, &b, &a)
        );
        assert_ne!(
            default_session_path(root, &a, &a),
            default_session_path(root, &a, &b)
        );
    }
    #[test]
    fn selects_only_accessible_workspace_and_validates_number() {
        let ids =
            parse_tenants(&json!({"tenants":[{"tenantId":"one"},{"tenantId":"two"}]})).unwrap();
        assert_eq!(choose_tenant(&ids, "2").unwrap(), "two");
        assert!(choose_tenant(&ids, "0").is_err());
        assert!(choose_tenant(&ids, "3").is_err());
        assert_eq!(choose_tenant(&ids[..1], "").unwrap(), "one");
        assert!(parse_tenants(&json!({"tenants":[{"tenantId":""}]})).is_err());
    }
    #[test]
    fn paste_is_atomic_and_preserves_multiline_text() {
        let mut draft = String::from("before ");
        let (mut cancel, mut forget) = (true, true);
        apply_paste(&mut draft, "中文\r\n\t🌟", true, &mut cancel, &mut forget).unwrap();
        assert_eq!(draft, "before 中文\n\t🌟");
        assert!(!cancel && !forget);
        let saved = draft.clone();
        assert!(apply_paste(&mut draft, "bad\x1b[2J", true, &mut cancel, &mut forget).is_err());
        assert_eq!(draft, saved);
        assert!(
            apply_paste(
                &mut draft,
                &"x".repeat(MAX_DRAFT_BYTES),
                true,
                &mut cancel,
                &mut forget
            )
            .is_err()
        );
        assert_eq!(draft, saved);
    }
    #[test]
    fn paste_in_other_modes_cannot_change_draft_or_keep_confirmations() {
        let mut draft = String::from("existing");
        let (mut cancel, mut forget) = (true, true);
        apply_paste(&mut draft, "\n\t1", false, &mut cancel, &mut forget).unwrap();
        assert_eq!(draft, "existing");
        assert!(!cancel && !forget);
    }
    #[test]
    fn editor_wraps_cjk_paste_and_shows_end() {
        use ratatui::{backend::TestBackend, layout::Rect};
        let text = "开始中文🌟\n    more code\nLAST";
        let p = Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(ratatui::widgets::Borders::ALL));
        let (width, height) = (12u16, 4u16);
        let count = p.line_count(width - 2);
        let scroll = count.saturating_sub(height as usize) as u16;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| f.render_widget(p.scroll((scroll, 0)), Rect::new(0, 0, width, height)))
            .unwrap();
        let b = terminal.backend().buffer();
        let rendered = (0..height)
            .map(|y| (0..width).map(|x| b[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("LAST"), "{rendered}");
    }
    #[test]
    fn modified_enter_inserts_line_while_plain_enter_does_not() {
        use crossterm::event::KeyEvent;
        assert!(is_newline_key(&KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::ALT
        )));
        assert!(is_newline_key(&KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::SHIFT
        )));
        assert!(!is_newline_key(&KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE
        )));
    }
}
