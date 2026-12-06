//! Small user-local theme selector. The command-line theme wins at startup.
use std::{io::{Read, Write}, path::{Path, PathBuf}};
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::{layout::{Position, Rect}, widgets::{Clear, List, ListItem, Paragraph}};
const THEMES: [(&str,&str);6] = [("mocha","Catppuccin Mocha"),("latte","Catppuccin Latte"),("frappe","Catppuccin Frappé"),("macchiato","Catppuccin Macchiato"),("nord","Nord"),("terminal","Terminal")];
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SettingsAction { None, Permissions, ToggleMouse }
pub(crate) struct Settings { path: PathBuf, selected: usize, original: usize, pub open: bool, area: Rect, list_rect: Rect, save_rect: Rect, cancel_rect: Rect, offset: usize, error: Option<String>, mouse: bool, permissions: bool, mouse_rect: Rect, permissions_rect: Rect }
impl Settings {
 pub(crate) fn new(path: PathBuf, explicit: Option<&str>) -> Result<Self,String> {
  let loaded = read_theme(&path); let error=loaded.as_ref().err().cloned();
  let name = explicit.or_else(|| loaded.as_ref().ok().and_then(|v|v.as_deref())).unwrap_or("mocha");
  let name=name.strip_prefix("catppuccin-").unwrap_or(name);
  let selected=THEMES.iter().position(|v|v.0==name).ok_or("Unknown TUI theme")?;
  crate::tui_style::configure(Some(THEMES[selected].0))?;
  Ok(Self{path,selected,original:selected,open:false,area:Rect::default(),list_rect:Rect::default(),save_rect:Rect::default(),cancel_rect:Rect::default(),offset:0,error,mouse:false,permissions:false,mouse_rect:Rect::default(),permissions_rect:Rect::default()})
 }
 pub(crate) fn show(&mut self) { self.original=self.selected;self.open=true; }
 fn save(&mut self) { match save_theme(&self.path,THEMES[self.selected].0) { Ok(())=>{self.original=self.selected;self.open=false;self.error=None},Err(e)=>self.error=Some(e) } }
 fn cancel(&mut self) { self.preview(self.original); self.open=false; }
 fn preview(&mut self, n:usize) {self.selected=n.min(THEMES.len()-1);let _=crate::tui_style::configure(Some(THEMES[self.selected].0));}
 pub(crate) fn set_context(&mut self, mouse: bool, permissions: bool) { self.mouse=mouse; self.permissions=permissions; }
 pub(crate) fn handle(&mut self,event:&Event) -> SettingsAction {
  match event {
   Event::Key(k) if k.kind==KeyEventKind::Press => match k.code {
    KeyCode::Up=>self.preview(self.selected.saturating_sub(1)),KeyCode::Down=>self.preview(self.selected.saturating_add(1)),
    KeyCode::Esc=>self.cancel(),
    KeyCode::Enter=>self.save(), KeyCode::F(7)=>return SettingsAction::ToggleMouse, KeyCode::Char('p') if self.permissions=>{self.cancel();return SettingsAction::Permissions}, _=>{}
   },
   Event::Mouse(m) if m.kind==MouseEventKind::Down(MouseButton::Left) => {let p=Position::new(m.column,m.row); if self.mouse_rect.contains(p) { return SettingsAction::ToggleMouse; } else if self.permissions && self.permissions_rect.contains(p) { self.cancel(); return SettingsAction::Permissions; } else if self.save_rect.contains(p) { self.save(); } else if self.cancel_rect.contains(p) { self.cancel(); } else if self.list_rect.contains(p) { let i=self.offset+usize::from(p.y-self.list_rect.y); if i<THEMES.len() {self.preview(i)} }}, _=>{}
  }
  SettingsAction::None
 }
 pub(crate) fn draw(&mut self, f:&mut ratatui::Frame<'_>, area:Rect) {
  let w=area.width.min(34);let h=area.height.min(13);self.area=Rect::new(area.x+(area.width-w)/2,area.y+(area.height-h)/2,w,h);
  let inner=self.area.inner(ratatui::layout::Margin::new(1,1)); let buttons_h=u16::from(inner.height>0); let error_h=u16::from(self.error.is_some() && inner.height>1);
  let extra=inner.height.saturating_sub(buttons_h+error_h).min(2); let list_h=inner.height.saturating_sub(buttons_h+error_h+extra); self.list_rect=Rect::new(inner.x,inner.y,inner.width,list_h);
  let button_y=inner.y+inner.height.saturating_sub(buttons_h);self.save_rect=Rect::new(inner.x,button_y,inner.width.min(8),buttons_h);self.cancel_rect=Rect::new(inner.x+self.save_rect.width,button_y,inner.width.saturating_sub(self.save_rect.width).min(10),buttons_h);
  let visible=usize::from(list_h); if self.selected < self.offset { self.offset=self.selected; } if visible>0 && self.selected >= self.offset+visible { self.offset=self.selected+1-visible; }
  f.render_widget(Clear,self.area);f.render_widget(crate::tui_style::dialog("Settings"),self.area);
  let rows=THEMES.iter().enumerate().skip(self.offset).map(|(i,(_,label))| {let l=if i==self.selected {format!("› {label}")} else {format!("  {label}")};let item=ListItem::new(l);if i==self.selected{item.style(crate::tui_style::accent())}else{item}}).collect::<Vec<_>>();
  f.render_widget(List::new(rows),self.list_rect);
  self.mouse_rect=Rect::new(inner.x,inner.y+list_h,inner.width,u16::from(extra>0)); self.permissions_rect=Rect::new(inner.x,inner.y+list_h+u16::from(extra>0),inner.width,u16::from(extra>1));
  f.render_widget(Paragraph::new(if self.mouse {"F7 Mouse: on"} else {"F7 Mouse: off"}),self.mouse_rect);
  f.render_widget(Paragraph::new(if self.permissions {"p  Super Agent permissions"} else {"Super Agent permissions —"}),self.permissions_rect);
  if let Some(error)=&self.error {if error_h>0 {f.render_widget(Paragraph::new(error.as_str()).style(crate::tui_style::error()),Rect::new(inner.x,inner.y+list_h+extra,inner.width,error_h));}}
  f.render_widget(Paragraph::new("[Save]"),self.save_rect); f.render_widget(Paragraph::new("[Cancel]"),self.cancel_rect);
 }
}
fn read_theme(path:&Path)->Result<Option<String>,String>{
 match pharos_platform::open_private_file(path) { Ok(mut f)=>{let mut b=String::new();f.read_to_string(&mut b).map_err(|_|"Cannot read settings")?;let v:serde_json::Value=serde_json::from_str(&b).map_err(|_|"Invalid settings")?;let name=v.get("theme").and_then(|x|x.as_str()).ok_or("Invalid settings")?;if !THEMES.iter().any(|t|t.0==name){return Err("Invalid settings".into())}Ok(Some(name.into()))},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(_)=>Err("Cannot read settings".into()) }
}
fn save_theme(path:&Path,name:&str)->Result<(),String>{
 let dir=path.parent().ok_or("Cannot save settings")?;pharos_platform::create_private_dir(dir).map_err(|_|"Cannot save settings")?;
 let temp=dir.join(format!(".settings-{}.tmp",uuid::Uuid::new_v4()));
 let result=(||{let mut f=pharos_platform::create_private_file(&temp).map_err(|_|"Cannot save settings")?;write!(f,"{{\"theme\":\"{}\"}}",name).and_then(|_|f.sync_all()).map_err(|_|"Cannot save settings")?;drop(f);std::fs::rename(&temp,path).map_err(|_|"Cannot save settings")?;Ok(())})();if result.is_err(){let _=std::fs::remove_file(temp);}result
}
#[cfg(test)] mod tests {
 use super::*;
 use crossterm::event::{KeyEvent,KeyModifiers};
 fn key(code:KeyCode)->Event{Event::Key(KeyEvent::new(code,KeyModifiers::NONE))}
 #[test] fn preview_cancel_save_and_override(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("private").join("settings.json");let mut s=Settings::new(path.clone(),None).unwrap();s.show();s.handle(&key(KeyCode::Down));assert_eq!(s.selected,1);s.handle(&key(KeyCode::Esc));assert_eq!(s.selected,0);assert!(!path.exists());s.show();s.handle(&key(KeyCode::Down));s.handle(&key(KeyCode::Enter));assert!(!s.open);assert_eq!(read_theme(&path).unwrap().as_deref(),Some("latte"));assert_eq!(Settings::new(path.clone(),Some("nord")).unwrap().selected,4);assert_eq!(Settings::new(path,None).unwrap().selected,1);}
 #[test] fn invalid_config_is_visible_and_narrow_modal_draws(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("private").join("settings.json");pharos_platform::create_private_dir(path.parent().unwrap()).unwrap();let mut f=pharos_platform::create_private_file(&path).unwrap();f.write_all(b"bad").unwrap();drop(f);let mut s=Settings::new(path,None).unwrap();assert!(s.error.is_some());s.show();let mut t=ratatui::Terminal::new(ratatui::backend::TestBackend::new(20,8)).unwrap();t.draw(|f|s.draw(f,f.area())).unwrap();assert!(s.area.width<=20&&s.area.height<=8);s.handle(&key(KeyCode::Esc));assert!(!s.open);}
 #[test] fn mouse_save_cancel_and_error_are_visible() {
  use crossterm::event::{MouseEvent,MouseEventKind,MouseButton};
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("private").join("settings.json");pharos_platform::create_private_dir(path.parent().unwrap()).unwrap();let mut file=pharos_platform::create_private_file(&path).unwrap();file.write_all(b"bad").unwrap();drop(file);
  let mut s=Settings::new(path.clone(),None).unwrap();s.show();let mut t=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();t.draw(|f|s.draw(f,f.area())).unwrap();let buffer=t.backend().buffer().content().iter().map(|c|c.symbol()).collect::<String>();assert!(buffer.contains("Invalid settings")&&buffer.contains("[Save]")&&buffer.contains("[Cancel]"));
  let click=|r:Rect|Event::Mouse(MouseEvent{kind:MouseEventKind::Down(MouseButton::Left),column:r.x,row:r.y,modifiers:KeyModifiers::NONE});
  s.handle(&click(Rect::new(s.list_rect.x,s.list_rect.y+1,1,1)));assert_eq!(s.selected,1);s.handle(&click(s.cancel_rect));assert!(!s.open&&s.selected==0);
  s.show();s.handle(&key(KeyCode::Down));t.draw(|f|s.draw(f,f.area())).unwrap();s.handle(&click(s.save_rect));assert!(!s.open);assert_eq!(read_theme(&path).unwrap().as_deref(),Some("latte"));
 }

 #[test] fn permissions_entry_is_disabled_or_draft_scoped() {
  use crossterm::event::{MouseEvent,MouseEventKind,MouseButton};
  let dir=tempfile::tempdir().unwrap();let mut s=Settings::new(dir.path().join("settings.json"),None).unwrap();
  let mut t=ratatui::Terminal::new(ratatui::backend::TestBackend::new(80,24)).unwrap();
  s.show();s.set_context(true,false);t.draw(|f|s.draw(f,f.area())).unwrap();
  let click=|r:Rect|Event::Mouse(MouseEvent{kind:MouseEventKind::Down(MouseButton::Left),column:r.x,row:r.y,modifiers:KeyModifiers::NONE});
  assert_eq!(s.handle(&click(s.permissions_rect)),SettingsAction::None);assert!(s.open);
  s.set_context(true,true);assert_eq!(s.handle(&click(s.permissions_rect)),SettingsAction::Permissions);assert!(!s.open);assert!(!s.path.exists());
 }

}
