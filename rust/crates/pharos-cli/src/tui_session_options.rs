//! Session input controls reflect only capabilities returned by the owning Node.
use serde_json::{json, Value};
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind, MouseButton};
use ratatui::{layout::{Position,Rect},widgets::{Clear,Paragraph},text::Line};

#[derive(Default)]
pub(crate) struct Options {
    pub config: Value,
    pub open: bool,
    pub selected: usize,
    pub choice: usize,
    pub scroll: usize,
    pub visible_options: usize,
    pub options_y: u16,
    pub notice: String,
    pub bar: Rect,
    pub modal: Rect,
}
impl Options {
    const FIELDS: [&'static str; 5] = ["model", "reasoningEffort", "approvalPolicy", "sandbox", "mode"];
    fn known_field(&self, index: usize) -> bool {
        let item = &self.config["inputConfig"][Self::FIELDS[index]];
        item["current"].as_str().is_some() || item["pending"].as_str().is_some() || item["options"].as_array().is_some_and(|v| !v.is_empty())
    }
    fn field(&self) -> &Value { &self.config["inputConfig"][Self::FIELDS[self.selected.min(4)]] }
    fn label(index: usize) -> &'static str { ["Model", "Thinking", "Permissions", "Sandbox", "Mode"][index.min(4)] }
    fn values(&self) -> Vec<String> {
        let values: Vec<String> = self.field()["options"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if self.selected != 1 { return values; }
        let model = self.config["inputConfig"]["model"]["pending"].as_str().or_else(|| self.config["inputConfig"]["model"]["current"].as_str());
        let catalog = self.config["inputConfig"]["models"].as_array();
        let allowed = model.and_then(|id| catalog.and_then(|list| list.iter().find(|m| m["id"] == id))).and_then(|m|m["reasoningEfforts"].as_array());
        values.into_iter().filter(|v| allowed.is_some_and(|a| a.iter().any(|entry| entry.as_str() == Some(v)))).collect()
    }
    pub fn reset(&mut self) { *self = Self::default(); }
    pub fn known_command(&self, draft: &str) -> bool {
        let name = draft.split_whitespace().next().unwrap_or("");
        self.config["nativeCommands"].as_array().is_some_and(|items| items.iter().any(|v| v["name"].as_str().is_some_and(|n| n == name || format!("/{n}") == name)))
    }
    pub fn complete_command(&self, draft: &str) -> Option<String> {
        if draft.contains(char::is_whitespace) { return None; }
        let mut matches = self.config["nativeCommands"].as_array()?.iter().filter_map(|v| v["name"].as_str()).map(|name| if name.starts_with('/') { name.to_owned() } else { format!("/{name}") }).filter(|name| name.starts_with(draft));
        let first = matches.next()?; if matches.next().is_some() { None } else { Some(format!("{first} ")) }
    }
    pub fn handle(&mut self, event:&Event) -> Option<Value> {
        if !self.open {
            if !(0..Self::FIELDS.len()).any(|i| self.known_field(i)) { return None; }
            if matches!(event, Event::Key(k) if k.kind==KeyEventKind::Press && k.code==KeyCode::Char('e') && k.modifiers.contains(crossterm::event::KeyModifiers::CONTROL)) { self.selected=(0..Self::FIELDS.len()).find(|&i| self.known_field(i)).unwrap_or(0); self.open=true; self.choice=0; self.scroll=0; }
            if let Event::Mouse(m) = event {
                if m.kind==MouseEventKind::Down(MouseButton::Left) && self.bar.contains(Position::new(m.column,m.row)) && self.bar.width >= 3 {
                    let offset = m.column - self.bar.x;
                    let selected = if offset < self.bar.width / 3 { 0 } else if offset < (u32::from(self.bar.width) * 2 / 3) as u16 { 1 } else { 2 };
                    if self.known_field(selected) { self.selected=selected; self.open=true; self.choice=0; self.scroll=0; }
                }
            }
            return None;
        }
        match event {
            Event::Key(k) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Esc => self.open=false,
                KeyCode::Left => { for n in 1..=Self::FIELDS.len() { let i=(self.selected+Self::FIELDS.len()-n)%Self::FIELDS.len(); if self.known_field(i) { self.selected=i; break; } } self.choice=0; self.scroll=0; },
                KeyCode::Right | KeyCode::Tab => { for n in 1..=Self::FIELDS.len() { let i=(self.selected+n)%Self::FIELDS.len(); if self.known_field(i) { self.selected=i; break; } } self.choice=0; self.scroll=0; },
                KeyCode::Up => self.choice=self.choice.saturating_sub(1),
                KeyCode::Down => self.choice=(self.choice+1).min(self.values().len().saturating_sub(1)),
                KeyCode::Enter => return self.choose(), _=>{}
            },
            Event::Mouse(m) if m.kind==MouseEventKind::Down(MouseButton::Left) && self.modal.contains(Position::new(m.column,m.row)) => {
                if m.row < self.options_y || m.row >= self.options_y.saturating_add(self.visible_options as u16) || m.column <= self.modal.x || m.column >= self.modal.right().saturating_sub(1) { return None; }
                self.choice=self.scroll + usize::from(m.row-self.options_y); return self.choose();
            }, _=>{}
        }
        None
    }
    fn choose(&mut self) -> Option<Value> {
        if self.field()["writable"] != true { return None; }
        let field=Self::FIELDS[self.selected]; let value=self.values().get(self.choice)?.clone();
        let patch = if field == "model" {
            let catalog = self.config["inputConfig"]["models"].as_array()?;
            let model = catalog.iter().find(|m| m["id"] == value)?;
            let allowed = model["reasoningEfforts"].as_array()?;
            let effort = &self.config["inputConfig"]["reasoningEffort"];
            let valid = |candidate: &str| allowed.iter().any(|v|v.as_str()==Some(candidate));
            let choice = effort["pending"].as_str().filter(|v| valid(v))
                .or_else(|| effort["current"].as_str().filter(|v| valid(v)))
                .or_else(|| model["defaultReasoningEffort"].as_str().filter(|v| valid(v)));
            if let Some(choice) = choice { json!({"model":value,"reasoningEffort":choice}) }
            else if allowed.is_empty() && effort["pending"].is_null() { json!({"model":value}) }
            else { self.notice = "No compatible thinking choice".into(); return None; }
        } else { json!({(field):value}) };
        self.notice.clear(); self.open=false; Some(patch)
    }
    pub fn draw(&mut self, frame:&mut ratatui::Frame<'_>, bar:Rect, area:Rect, draft:&str) {
        self.bar=bar;
        let hint = if draft.starts_with('/') { self.complete_command(draft).map(|name| format!("{name} · Tab")) } else { None };
        if let Some(hint) = hint { let hint: String=hint.chars().filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect(); frame.render_widget(Paragraph::new(hint).style(crate::tui_style::muted()), bar); }
        else if !self.config["inputConfig"].is_null() {
            for (i,field) in Self::FIELDS.iter().take(3).enumerate() {
                let left=bar.x + (u32::from(bar.width)*i as u32/3) as u16;
                let right=bar.x + (u32::from(bar.width)*(i+1) as u32/3) as u16;
                let item=&self.config["inputConfig"][field];
                if !self.known_field(i) { continue; }
                let value=item["current"].as_str().unwrap_or("—");
                let pending=item["pending"].as_str().map(|p|format!(" → {p} (next turn)")).unwrap_or_default();
                let text: String=format!("{}: {value}{pending}",Self::label(i)).chars().filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
                frame.render_widget(Paragraph::new(text).style(crate::tui_style::muted()),Rect::new(left,bar.y,right-left,bar.height));
            }
        }
        if !self.open { return; }
        let width=area.width.min(60); let height=area.height.min(12); self.modal=Rect::new(area.x+(area.width-width)/2,area.y+(area.height-height)/2,width,height);
        frame.render_widget(Clear,self.modal);
        let mut lines=vec![Line::raw(format!("{} · ←/→ field · Esc close", Self::label(self.selected)))];
        let options=self.values();
        let readonly=self.field()["writable"] != true;
        if readonly { lines.push(Line::raw("Read only")); }
        if !self.notice.is_empty() { lines.push(Line::raw(self.notice.clone())); }
        let extra = u16::from(readonly) + u16::from(!self.notice.is_empty());
        self.visible_options=usize::from(height.saturating_sub(3 + extra));
        self.options_y=self.modal.y.saturating_add(2 + extra);
        if self.visible_options > 0 {
            if self.choice < self.scroll { self.scroll=self.choice; }
            if self.choice >= self.scroll + self.visible_options { self.scroll=self.choice + 1 - self.visible_options; }
            self.scroll=self.scroll.min(options.len().saturating_sub(self.visible_options));
        }
        for (i,item) in options.iter().enumerate().skip(self.scroll).take(self.visible_options) { let safe: String = item.chars().filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect(); lines.push(Line::raw(format!("{} {safe}",if i==self.choice {"›"} else {" "}))); }
        frame.render_widget(Paragraph::new(lines).block(crate::tui_style::dialog("Session options")),self.modal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    #[test]
    fn commands_come_only_from_advertised_directory() {
        let mut o=Options::default();
        assert!(!o.known_command("/clear"));
        o.config=json!({"nativeCommands":[{"name":"clear"},{"name":"compact"}]});
        assert!(o.known_command("/clear now"));
        assert!(!o.known_command("/unknown"));
        assert_eq!(o.complete_command("/cle"),Some("/clear ".into()));
        assert_eq!(o.complete_command("/c"),None);
    }
    #[test]
    fn mouse_targets_the_correct_control_in_non_divisible_width() {
        let mut o=Options::default(); o.bar=Rect::new(4,4,23,1);
        o.config=json!({"inputConfig":{"model":{"current":"one"},"reasoningEffort":{"current":"low"},"approvalPolicy":{"current":"ask"}}});
        let click=Event::Mouse(crossterm::event::MouseEvent {kind:MouseEventKind::Down(MouseButton::Left),column:4+7,row:4,modifiers:KeyModifiers::NONE});
        o.handle(&click); assert!(o.open); assert_eq!(o.selected,1);
    }
    #[test]
    fn scrolling_and_mouse_pick_the_visible_option() {
        let mut o=Options::default(); o.open=true;
        let list:Vec<String>=(0..20).map(|i|format!("model{i:02}")).collect();
        let models:Vec<Value>=list.iter().map(|id|json!({"id":id,"reasoningEfforts":[],"defaultReasoningEffort":null})).collect();
        o.config=json!({"inputConfig":{"model":{"options":list,"writable":true},"models":models}});
        let mut term=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
        for _ in 0..15 { o.handle(&Event::Key(KeyEvent::new(KeyCode::Down,KeyModifiers::NONE))); }
        term.draw(|f|o.draw(f,Rect::new(0,20,60,1),f.area(),"")).unwrap();
        assert!(o.scroll > 0 && o.choice>=o.scroll && o.choice < o.scroll+o.visible_options);
        let label:String=(0..80).map(|x|term.backend().buffer()[(x,o.options_y)].symbol()).collect();
        assert!(label.contains(&format!("model{:02}",o.scroll)));
        let click=Event::Mouse(crossterm::event::MouseEvent {kind:MouseEventKind::Down(MouseButton::Left),column:o.modal.x+2,row:o.options_y,modifiers:KeyModifiers::NONE});
        assert_eq!(o.handle(&click),Some(json!({"model":format!("model{:02}",o.scroll)})));
    }
    #[test]
    fn effort_choices_follow_pending_model_catalog() {
        let mut o=Options::default(); o.selected=1;
        o.config=json!({"inputConfig":{"model":{"current":"one","pending":"two"},"reasoningEffort":{"options":["low","high"],"writable":true},"models":[{"id":"two","reasoningEfforts":["high"],"defaultReasoningEffort":"high"}]}});
        assert_eq!(o.values(),vec!["high"]);
    }
    #[test]
    fn read_only_options_cannot_be_submitted() {
        let mut o=Options::default(); o.open=true;
        o.config=json!({"inputConfig":{"model":{"current":"old","pending":"new","options":["new"],"writable":false},"models":[{"id":"new","reasoningEfforts":[],"defaultReasoningEffort":null}]}});
        let enter=Event::Key(KeyEvent::new(KeyCode::Enter,KeyModifiers::NONE));
        assert!(o.handle(&enter).is_none());
        o.config["inputConfig"]["model"]["writable"]=json!(true);
        assert_eq!(o.handle(&enter),Some(json!({"model":"new"})));
        assert_eq!(o.config["inputConfig"]["model"]["current"],"old");
    }
}
