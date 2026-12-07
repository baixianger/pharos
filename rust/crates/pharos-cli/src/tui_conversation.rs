use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Paragraph, Wrap},
};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Transcript {
    blocks: Vec<Block>,
    kind: TranscriptKind,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum TranscriptKind {
    #[default]
    Chat,
    Coding,
}
struct Block {
    id: String,
    title: String,
    body: String,
    fold: bool,
    human: bool,
    identity: String,
}
#[derive(Default)]
pub(crate) struct TranscriptState {
    expanded: HashSet<String>,
    all: bool,
}
pub(crate) struct RenderedTranscript {
    pub text: Text<'static>,
    pub line_count: usize,
    hits: Vec<(usize, usize, String)>,
}

impl TranscriptState {
    pub(crate) fn toggle_all(&mut self) {
        self.all = !self.all;
        self.expanded.clear();
    }
    fn open(&self, id: &str) -> bool {
        self.all ^ self.expanded.contains(id)
    }
}
impl RenderedTranscript {
    pub(crate) fn toggle_at(&self, visual_row: usize, state: &mut TranscriptState) -> bool {
        if let Some((_, _, id)) = self
            .hits
            .iter()
            .find(|(a, b, _)| visual_row >= *a && visual_row < *b)
        {
            if !state.expanded.remove(id) {
                state.expanded.insert(id.clone());
            }
            true
        } else {
            false
        }
    }
}
fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for x in chars.by_ref() {
                        if ('@'..='~').contains(&x) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(x) = chars.next() {
                        if x == '\u{7}' {
                            break;
                        }
                        if x == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if matches!(c, '\n' | '\t')
            || (!c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        {
            out.push(c);
        }
    }
    out
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn author_title(message: &Value) -> String {
    let author = message.get("author").unwrap_or(&Value::Null);
    let role = field(message, "role");
    let kind = field(author, "kind");
    let actor_id = field(author, "actorId");
    let name = [
        field(author, "displayName"),
        field(author, "name"),
        field(message, "displayName"),
        field(message, "name"),
    ]
    .into_iter()
    .map(str::trim)
    .find(|name| !name.is_empty() && *name != actor_id)
    .map(|name| clean(name).split_whitespace().collect::<Vec<_>>().join(" "))
    .filter(|name| !name.is_empty());
    let is_agent = matches!(role, "assistant" | "agent")
        || matches!(kind, "agent" | "assistant" | "superAgent" | "super_agent");
    let fallback = if matches!(kind, "superAgent" | "super_agent") {
        "Super Agent"
    } else if is_agent {
        "Agent"
    } else {
        "Member"
    };
    name.unwrap_or_else(|| fallback.to_owned())
}
fn identity_hash(identity: &str) -> u32 {
    identity.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    })
}
fn chat_face(identity: &str) -> String {
    const EYES: [(&str, &str); 10] = [
        ("•", "•"),
        ("ʘ", "ʘ"),
        ("=", "="),
        ("*", "*"),
        ("o", "o"),
        ("^", "^"),
        ("-", "-"),
        ("◕", "◕"),
        ("¬", "¬"),
        (">", "<"),
    ];
    const MOUTHS: [&str; 7] = ["_", "ω", "ε", "‿", "ᴗ", "ㅅ", "ᴥ"];
    let hash = identity_hash(identity) as usize;
    let (left, right) = EYES[hash % EYES.len()];
    format!(
        "{left}{}{right}",
        MOUTHS[(hash / EYES.len()) % MOUTHS.len()]
    )
}
const CHAT_IDENTITY_WIDTH: usize = 5;
fn add(blocks: &mut Vec<Block>, id: String, title: &str, body: &str, fold: bool) {
    blocks.push(Block {
        id,
        title: clean(title),
        body: clean(body),
        fold,
        human: false,
        identity: title.to_owned(),
    });
}
impl Transcript {
    pub(crate) fn from_turns(value: &Value) -> Result<Self, String> {
        Self::from_turn_rows(value.as_array().ok_or("Invalid Session history")?)
    }
    pub(crate) fn from_turn_rows(turns: &[Value]) -> Result<Self, String> {
        let mut blocks = Vec::new();
        for (i, t) in turns.iter().enumerate() {
            let id = t
                .get("turnId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("turn-{i}"));
            if let Some(parts) = t
                .get("parts")
                .and_then(Value::as_array)
                .filter(|p| !p.is_empty())
            {
                for (j, p) in parts.iter().enumerate() {
                    let key = format!("{id}:{j}:{}", field(p, "callId"));
                    match field(p, "type") {
                        "userText" => add(&mut blocks, key, "You", field(p, "text"), false),
                        "text" => add(&mut blocks, key, "Agent", field(p, "text"), false),
                        "reasoning" => {
                            let summary = field(p, "summary");
                            add(
                                &mut blocks,
                                key,
                                if summary.is_empty() {
                                    "Thinking"
                                } else {
                                    summary
                                },
                                field(p, "text"),
                                true,
                            );
                        }
                        "toolCall" => {
                            let mut details = String::new();
                            for k in ["input", "output", "diff", "error", "exitCode"] {
                                if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
                                    let s = v
                                        .as_str()
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| v.to_string());
                                    let label = match k {
                                        "input" => "Input",
                                        "output" => "Output",
                                        "diff" => "Changes",
                                        "error" => "Error",
                                        "exitCode" => "Exit code",
                                        _ => k,
                                    };
                                    if !details.is_empty() {
                                        details.push('\n');
                                    }
                                    details.push_str(&format!("{label}:\n{s}\n"));
                                }
                            }
                            let name = field(p, "name");
                            let name = if name.is_empty() { "Tool" } else { name };
                            let status = match field(p, "status") {
                                "preparing" => Some("Preparing"),
                                "running" => Some("Running"),
                                "completed" => Some("Done"),
                                "failed" => Some("Failed"),
                                "interrupted" => Some("Interrupted"),
                                _ => None,
                            };
                            let title =
                                status.map_or_else(|| name.to_owned(), |s| format!("{name} · {s}"));
                            add(&mut blocks, key, &title, &details, true);
                        }
                        "error" => add(&mut blocks, key, "Error", field(p, "message"), false),
                        _ => {
                            let label = field(p, "type");
                            let label = if label.is_empty() { "Event" } else { label };
                            let body: String = p.to_string().chars().take(2048).collect();
                            add(&mut blocks, key, label, &body, true);
                        }
                    }
                }
            } else if let Some(a) = t.get("assistantText").and_then(Value::as_array) {
                for (j, s) in a.iter().enumerate() {
                    if let Some(s) = s.as_str() {
                        add(&mut blocks, format!("{id}:{j}"), "Agent", s, false);
                    }
                }
            }
        }
        Ok(Self {
            blocks,
            kind: TranscriptKind::Coding,
        })
    }
    pub(crate) fn from_messages(value: &Value) -> Result<Self, String> {
        Self::from_message_rows(value.as_array().ok_or("Invalid messages")?)
    }
    pub(crate) fn from_message_rows(messages: &[Value]) -> Result<Self, String> {
        let mut blocks = Vec::new();
        for (i, m) in messages.iter().enumerate() {
            if let Some(body) = m.get("body").and_then(Value::as_str) {
                let id = m
                    .get("id")
                    .or_else(|| m.get("messageId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("message-{i}"));
                let title = author_title(m);
                add(&mut blocks, id, &title, body, false);
                let author = m.get("author").unwrap_or(&Value::Null);
                let role = field(m, "role");
                let kind = field(author, "kind");
                let block = blocks.last_mut().unwrap();
                block.human = !(matches!(role, "assistant" | "agent")
                    || matches!(kind, "agent" | "assistant" | "superAgent" | "super_agent"));
                block.identity = [
                    field(author, "actorId"),
                    field(author, "agentId"),
                    field(m, "userId"),
                ]
                .into_iter()
                .find(|value| !value.is_empty())
                .unwrap_or(&block.title)
                .to_owned();
            }
        }
        Ok(Self {
            blocks,
            kind: TranscriptKind::Chat,
        })
    }
    pub(crate) fn render(&self, state: &TranscriptState, width: u16) -> RenderedTranscript {
        let mut lines = Vec::new();
        let mut hits = Vec::new();
        let mut visual = 0;
        for b in &self.blocks {
            if !lines.is_empty() {
                lines.push(Line::default());
                visual += 1;
            }
            let coding_text = self.kind == TranscriptKind::Coding
                && !b.fold
                && matches!(b.title.as_str(), "You" | "Agent");
            let head = if self.kind == TranscriptKind::Chat {
                let shade = if b.human {
                    crate::tui_style::muted()
                } else {
                    crate::tui_style::chat_agent(identity_hash(&b.identity))
                };
                let fill = shade.fg.unwrap_or(ratatui::style::Color::Reset);
                let ink = crate::tui_style::base()
                    .bg
                    .unwrap_or(ratatui::style::Color::Reset);
                let face = chat_face(&b.identity);
                let gap = CHAT_IDENTITY_WIDTH.saturating_sub(Span::raw(face.clone()).width());
                Some(Line::from(vec![
                    Span::raw(format!("{face}{}", " ".repeat(gap))),
                    Span::styled(
                        format!(" {} ", b.title),
                        Style::default()
                            .fg(ink)
                            .bg(fill)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]))
            } else if coding_text {
                None
            } else {
                let title = if b.fold {
                    format!("{} {}", if state.open(&b.id) { "▾" } else { "▸" }, b.title)
                } else if b.title == "Error" {
                    "! Error".into()
                } else {
                    b.title.clone()
                };
                Some(Line::styled(
                    title,
                    if b.title == "Error" {
                        crate::tui_style::error()
                    } else {
                        crate::tui_style::reasoning()
                    },
                ))
            };
            if let Some(head) = head {
                let n = Paragraph::new(head.clone())
                    .wrap(Wrap { trim: false })
                    .line_count(width.max(1))
                    .max(1);
                if b.fold {
                    hits.push((visual, visual + n, b.id.clone()));
                }
                visual += n;
                lines.push(head);
            }
            if !b.fold || state.open(&b.id) {
                let mut body = if b.fold {
                    b.body
                        .lines()
                        .map(|line| Line::raw(line.to_owned()))
                        .collect::<Vec<_>>()
                } else {
                    markdown(&b.body)
                };
                if self.kind == TranscriptKind::Chat || coding_text && b.title == "You" {
                    for (i, line) in body.iter_mut().enumerate() {
                        let prefix = if self.kind == TranscriptKind::Coding && i == 0 {
                            "› "
                        } else if self.kind == TranscriptKind::Chat {
                            "     "
                        } else {
                            "  "
                        };
                        line.spans.insert(0, Span::raw(prefix));
                    }
                }
                let n = Paragraph::new(Text::from(body.clone()))
                    .wrap(Wrap { trim: false })
                    .line_count(width.max(1));
                visual += n;
                lines.extend(body);
            }
        }
        RenderedTranscript {
            text: Text::from(lines),
            line_count: visual,
            hits,
        }
    }
}
// Parse only bounded fenced blocks. The grammar and semantic theme are loaded
// once; the actual colours come from the active Pharos palette on every draw.
fn code_lines(source: &str, language: &str, budget: &mut usize) -> Vec<Line<'static>> {
    use std::{str::FromStr, sync::OnceLock};
    use syntect::{
        easy::HighlightLines,
        highlighting::{Color, ScopeSelectors, StyleModifier, Theme, ThemeItem},
        parsing::SyntaxSet,
    };
    static SYNTAX: OnceLock<SyntaxSet> = OnceLock::new();
    static THEME: OnceLock<Theme> = OnceLock::new();
    let fallback = || {
        source
            .lines()
            .map(|line| Line::styled(line.to_owned(), crate::tui_style::code()))
            .collect()
    };
    if source.len() > 32_768
        || source.len() > *budget
        || source.lines().any(|line| line.len() > 4_096)
    {
        return fallback();
    }
    let syntax_set = SYNTAX.get_or_init(SyntaxSet::load_defaults_newlines);
    let token = language
        .split(|c: char| c.is_whitespace() || c == ',')
        .next()
        .unwrap_or("");
    let Some(syntax) = syntax_set.find_syntax_by_token(token) else {
        return fallback();
    };
    *budget -= source.len();
    let theme = THEME.get_or_init(|| {
        let mut theme = Theme::default();
        theme.settings.foreground = Some(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        });
        for (selector, code) in [
            ("keyword, storage", 1),
            ("string", 2),
            ("constant, variable.language", 3),
            ("comment", 4),
            ("entity.name, support.function", 5),
            ("invalid", 6),
        ] {
            theme.scopes.push(ThemeItem {
                scope: ScopeSelectors::from_str(selector).expect("static syntax selector"),
                style: StyleModifier {
                    foreground: Some(Color {
                        r: code,
                        g: 0,
                        b: 0,
                        a: 255,
                    }),
                    ..StyleModifier::default()
                },
            });
        }
        theme
    });
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut lines = Vec::new();
    for line in source.split_inclusive('\n') {
        let Ok(regions) = highlighter.highlight_line(line, syntax_set) else {
            return fallback();
        };
        let spans = regions
            .into_iter()
            .filter_map(|(style, text)| {
                let text = text
                    .strip_suffix('\n')
                    .unwrap_or(text)
                    .strip_suffix('\r')
                    .unwrap_or(text.strip_suffix('\n').unwrap_or(text));
                (!text.is_empty()).then(|| {
                    Span::styled(
                        text.to_owned(),
                        crate::tui_style::syntax(style.foreground.r),
                    )
                })
            })
            .collect::<Vec<_>>();
        lines.push(Line::from(spans));
    }
    lines
}

/// Parse once into styled terminal lines; links remain visible, never executable.
fn markdown(s: &str) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut spans = Vec::new();
    let mut bold = 0usize;
    let mut italic = 0usize;
    let mut strike = 0usize;
    let mut code = false;
    let mut code_buffer = String::new();
    let mut code_language = String::new();
    let mut highlight_budget = 131_072;
    let mut heading = false;
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links = Vec::new();
    fn flush(lines: &mut Vec<Line<'static>>, spans: &mut Vec<Span<'static>>) {
        if !spans.is_empty() {
            lines.push(Line::from(std::mem::take(spans)));
        }
    }
    fn gap(lines: &mut Vec<Line<'static>>) {
        if lines.last().is_some_and(|l| !l.spans.is_empty()) {
            lines.push(Line::default());
        }
    }
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(s, options) {
        match event {
            Event::Start(Tag::Strong) => bold += 1,
            Event::End(TagEnd::Strong) => bold = bold.saturating_sub(1),
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Emphasis) => italic = italic.saturating_sub(1),
            Event::Start(Tag::Strikethrough) => strike += 1,
            Event::End(TagEnd::Strikethrough) => strike = strike.saturating_sub(1),
            Event::Start(Tag::Heading { .. }) => {
                flush(&mut lines, &mut spans);
                heading = true;
            }
            Event::End(TagEnd::Heading(_)) => {
                heading = false;
                flush(&mut lines, &mut spans);
                gap(&mut lines);
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                flush(&mut lines, &mut spans);
                if lists.is_empty() {
                    gap(&mut lines);
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut lines, &mut spans);
                code = true;
                let language = match kind {
                    CodeBlockKind::Fenced(lang) => clean(&lang),
                    CodeBlockKind::Indented => String::new(),
                };
                code_language = language.clone();
                code_buffer.clear();
                lines.push(Line::styled(
                    if language.is_empty() {
                        "Code".into()
                    } else {
                        language
                    },
                    crate::tui_style::muted(),
                ));
            }
            Event::End(TagEnd::CodeBlock) => {
                code = false;
                lines.extend(code_lines(
                    &code_buffer,
                    &code_language,
                    &mut highlight_budget,
                ));
                code_buffer.clear();
                gap(&mut lines);
            }
            Event::Start(Tag::List(start)) => {
                flush(&mut lines, &mut spans);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut lines, &mut spans);
                lists.pop();
                if lists.is_empty() {
                    gap(&mut lines);
                }
            }
            Event::Start(Tag::Item) => {
                flush(&mut lines, &mut spans);
                let indent = "  ".repeat(lists.len().saturating_sub(1));
                let prefix = match lists.last_mut() {
                    Some(Some(n)) => {
                        let prefix = format!("{n}. ");
                        *n = n.saturating_add(1);
                        prefix
                    }
                    _ => "• ".into(),
                };
                spans.push(Span::raw(format!("{indent}{prefix}")));
            }
            Event::End(TagEnd::Item) => flush(&mut lines, &mut spans),
            Event::TaskListMarker(checked) => {
                spans.push(Span::raw(if checked { "[x] " } else { "[ ] " }))
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(&mut lines, &mut spans);
                spans.push(Span::styled("│ ", crate::tui_style::muted()));
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut lines, &mut spans);
                gap(&mut lines);
            }
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                links.push(clean(&dest_url))
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some(url) = links.pop().filter(|url| !url.is_empty()) {
                    // Autolinks already display the destination.
                    let label = spans.iter().map(|s| s.content.as_ref()).collect::<String>();
                    if !label.ends_with(&url) {
                        spans.push(Span::styled(format!(" ({url})"), crate::tui_style::muted()));
                    }
                }
            }
            Event::SoftBreak => spans.push(Span::raw(" ")),
            Event::HardBreak => {
                flush(&mut lines, &mut spans);
            }
            Event::Rule => {
                flush(&mut lines, &mut spans);
                lines.push(Line::styled("───", crate::tui_style::muted()));
            }
            Event::Code(t) => spans.push(Span::styled(clean(&t), crate::tui_style::code())),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                if code {
                    code_buffer.push_str(&clean(&t));
                    continue;
                }
                let mut style = if code {
                    crate::tui_style::code()
                } else {
                    Style::default()
                };
                if bold > 0 || heading {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if italic > 0 {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if strike > 0 {
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }
                let value = clean(&t);
                let mut parts = value.split('\n').peekable();
                while let Some(part) = parts.next() {
                    spans.push(Span::styled(part.to_owned(), style));
                    if parts.peek().is_some() {
                        lines.push(Line::from(std::mem::take(&mut spans)));
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut lines, &mut spans);
    while lines.last().is_some_and(|l| l.spans.is_empty()) {
        lines.pop();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an explicitly supplied real Node history response; never fetches or sends"]
    fn real_node_execution_history_preserves_tool_expansion() {
        let path =
            std::env::var("PHAROS_REAL_HISTORY_RESPONSE").expect("real history response path");
        let page: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let turns = page["turns"].as_array().expect("actual Node page");
        let tool_count = turns
            .iter()
            .flat_map(|t| t["parts"].as_array().into_iter().flatten())
            .filter(|p| p["type"] == "toolCall")
            .count();
        assert!(tool_count > 0, "real Node response has no tools");
        let transcript = Transcript::from_turns(&page["turns"]).unwrap();
        let mut state = TranscriptState::default();
        let collapsed = transcript.render(&state, 100);
        assert!(!collapsed.hits.is_empty());
        let first = &collapsed.hits[0];
        let body = &transcript
            .blocks
            .iter()
            .find(|b| b.id == first.2)
            .unwrap()
            .body;
        assert!(!body.is_empty(), "real tool has no expandable details");
        assert!(collapsed.toggle_at(first.0, &mut state));
        let expanded = transcript.render(&state, 100);
        assert!(expanded.line_count > collapsed.line_count);
        assert_eq!(transcript.kind, TranscriptKind::Coding);
        eprintln!(
            "real Node history: {} turns, {} tools, expansion passed",
            turns.len(),
            tool_count
        );
    }
    use serde_json::json;
    #[test]
    fn markdown_keeps_links_lists_html_and_code_literal() {
        let body = "3. first\n4. second\n\n[docs](https://example.com/a)\n\n<details>raw</details>\n\n```diff\n--- old\n+++ new\n+added\n```";
        let text = markdown(body);
        let plain = text
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plain.contains("3. first\n4. second"), "{plain}");
        assert!(plain.contains("docs (https://example.com/a)"), "{plain}");
        assert!(plain.contains("<details>raw</details>"), "{plain}");
        assert!(plain.contains("--- old\n+++ new\n+added"), "{plain}");
    }
    #[test]
    fn fold_hit_tracks_wrap_and_resize() {
        let t=Transcript::from_turns(&json!([{"turnId":"one","parts":[{"type":"text","text":"中文很长的消息 中文很长的消息"},{"type":"reasoning","text":"secret"},{"type":"toolCall","callId":"a","name":"read","status":"completed","output":"value"}]}])).unwrap();
        let mut s = TranscriptState::default();
        let r = t.render(&s, 8);
        let row = r.hits[0].0;
        assert!(row > 2);
        assert!(r.toggle_at(row, &mut s));
        assert!(format!("{:?}", t.render(&s, 8).text).contains("secret"));
        let r2 = t.render(&s, 30);
        assert!(r2.toggle_at(r2.hits[0].0, &mut s));
        assert!(!format!("{:?}", t.render(&s, 30).text).contains("secret"));
    }
    #[test]
    fn markdown_and_controls() {
        let t=Transcript::from_messages(&json!([{"id":"1","role":"user","body":"# Title\n**bold** and *italic* `code`\n```rs\nlet x = 1;\n```\n\u{001b}[31mred\u{202e}evil"}])).unwrap();
        let x = t.render(&TranscriptState::default(), 80).text;
        let debug = format!("{x:?}");
        assert!(
            x.lines
                .iter()
                .flat_map(|l| &l.spans)
                .any(|s| s.style.add_modifier.contains(Modifier::BOLD))
        );
        assert!(
            x.lines
                .iter()
                .flat_map(|l| &l.spans)
                .any(|s| s.style.add_modifier.contains(Modifier::ITALIC))
        );
        assert!(debug.contains("rs"));
        assert!(!debug.contains("\\u{1b}"));
        assert!(!debug.contains("\\u{202e}"));
    }
    #[test]
    fn unknowns_do_not_invent_tools() {
        let t = Transcript::from_messages(
            &json!([{"body":"Tool: hi","author":{"actorId":"alice"}},{"id":"missing"}]),
        )
        .unwrap();
        let r = t.render(&TranscriptState::default(), 80);
        assert!(r.hits.is_empty());
        assert!(Transcript::from_turns(&json!({})).is_err());
        assert!(Transcript::from_messages(&json!({})).is_err());
    }
    #[test]
    fn message_headers_hide_ids_but_preserve_body_and_real_names() {
        use ratatui::{Terminal, backend::TestBackend};
        let id = "12345678-1234-1234-1234-123456789012";
        let messages = json!([
            {"author":{"actorId":id},"body":format!("quoted {id}")},
            {"author":{"actorId":id},"body":"again"},
            {"author":{"actorId":"another","displayName":"明明"},"body":"hello"},
            {"role":"user","body":"mine"}
        ]);
        let transcript = Transcript::from_messages(&messages).unwrap();
        assert_eq!(transcript.blocks[0].title, transcript.blocks[1].title);
        assert!(!transcript.blocks[0].title.contains(id));
        let rendered = transcript.render(&TranscriptState::default(), 80);
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(
                    Paragraph::new(rendered.text).wrap(Wrap { trim: false }),
                    f.area(),
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let visible = (0..16)
            .map(|y| {
                let mut row = String::new();
                let mut x = 0;
                while x < 80 {
                    let symbol = buffer[(x, y)].symbol();
                    row.push_str(symbol);
                    x += Line::raw(symbol).width().max(1) as u16;
                }
                row
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(visible.matches(id).count(), 1);
        assert!(visible.contains("明明"));
        assert!(visible.contains("Member"));
    }
    #[test]
    fn code_highlighting_uses_palette_and_falls_back_without_losing_text() {
        let source = "fn main() { let x = 42; }\n";
        crate::tui_style::configure(Some("mocha")).unwrap();
        let dark = code_lines(source, "rust", &mut 1000);
        assert!(
            dark[0].spans.len() > 1,
            "Rust should have multiple syntax regions"
        );
        let text = dark[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert_eq!(text, source.trim_end());
        crate::tui_style::configure(Some("latte")).unwrap();
        let light = code_lines(source, "rust", &mut 1000);
        assert_ne!(dark[0].spans[0].style, light[0].spans[0].style);
        let unknown = code_lines(source, "not-a-real-language", &mut 1000);
        assert_eq!(unknown[0].spans[0].content, source.trim_end());
        let bounded = code_lines(source, "rust", &mut 2);
        assert_eq!(bounded[0].spans[0].content, source.trim_end());
        crate::tui_style::configure(Some("mocha")).unwrap();
    }
    #[test]
    fn chat_identity_uses_names_and_filled_labels_without_ids() {
        let t = Transcript::from_messages(&json!([
            {"role":"user","author":{"actorId":"id1","displayName":"Pai"},"body":"hello"},
            {"role":"assistant","author":{"actorId":"id2","displayName":"Nova"},"body":"reply"},
        ]))
        .unwrap();
        let rendered = t.render(&TranscriptState::default(), 40);
        let lines = &rendered.text.lines;
        assert_eq!(lines[0].spans[0].width(), CHAT_IDENTITY_WIDTH);
        assert!(!lines[0].spans[0].content.trim().is_empty());
        assert_eq!(lines[0].spans[1].content, " Pai ");
        assert!(lines[0].spans[1].style.bg.is_some());
        assert_eq!(lines[1].spans[0].width(), CHAT_IDENTITY_WIDTH);
        assert!(lines[1].spans[0].content.trim().is_empty());
        let text = format!("{:?}", rendered.text);
        assert!(text.contains(" Nova ") && !text.contains("id1") && !text.contains("id2"));
    }
    #[test]
    fn chat_identity_stays_stable_across_messages_and_display_name_changes() {
        let t = Transcript::from_messages(&json!([
            {"id":"first","role":"assistant","author":{"actorId":"same-actor","displayName":"Nova"},"body":"one"},
            {"id":"second","role":"assistant","author":{"actorId":"same-actor","displayName":"Renamed"},"body":"two"},
            {"id":"third","role":"assistant","author":{"actorId":"another-actor","displayName":"Nova"},"body":"three"}
        ])).unwrap();
        let rendered = t.render(&TranscriptState::default(), 40);
        let headers = rendered
            .text
            .lines
            .iter()
            .filter(|line| {
                line.spans
                    .get(1)
                    .is_some_and(|span| span.style.bg.is_some())
            })
            .collect::<Vec<_>>();
        assert_eq!(headers.len(), 3);
        assert_eq!(headers[0].spans[0].content, headers[1].spans[0].content);
        assert_eq!(headers[0].spans[1].style, headers[1].spans[1].style);
        assert_ne!(headers[0].spans[0].content, headers[2].spans[0].content);
        assert!(headers[1].spans[1].content.contains("Renamed"));
    }
    #[test]
    fn face_bank_has_variety_and_keeps_wide_mouths_aligned() {
        let faces = (0..1000)
            .map(|id| chat_face(&format!("member-{id}")))
            .collect::<std::collections::HashSet<_>>();
        assert!(faces.len() >= 60, "group chats need a varied face bank");
        for mouth in ["ω", "ε", "ㅅ"] {
            assert!(faces.iter().any(|face| face.contains(mouth)));
        }
        for face in &faces {
            assert!(Span::raw(face.clone()).width() < CHAT_IDENTITY_WIDTH);
        }
    }
    #[test]
    fn coding_timeline_has_no_chat_roles_and_retains_unknown_events() {
        let t = Transcript::from_turns(&json!([{"turnId":"x","parts":[
            {"type":"userText","text":"Fix it"}, {"type":"toolCall","name":"read","status":"completed","output":"found"},
            {"type":"futureThing","payload":"actual"}, {"type":"text","text":"Done"}
        ]}])).unwrap();
        let mut state = TranscriptState::default();
        state.toggle_all();
        let text = format!("{:?}", t.render(&state, 60).text);
        assert!(
            text.contains("Fix it")
                && text.contains("found")
                && text.contains("actual")
                && text.contains("Done")
        );
        assert!(!text.contains("› You") && !text.contains("● Agent"));
    }

    #[test]
    fn coding_stream_preserves_order_and_real_tool_details() {
        let t = Transcript::from_turns(&json!([{"turnId":"one","parts":[
            {"type":"userText","text":"Fix this"},
            {"type":"reasoning","text":"Inspect first"},
            {"type":"toolCall","callId":"t","name":"read","status":"running","input":"src/main.rs","output":"partial"},
            {"type":"text","text":"Working on it"},
            {"type":"error","message":"Could not read"}
        ]}])).unwrap();
        let mut state = TranscriptState::default();
        state.toggle_all();
        let rendered = format!("{:?}", t.render(&state, 80).text);
        let markers = [
            "Fix this",
            "Inspect first",
            "read · Running",
            "src/main.rs",
            "partial",
            "Working on it",
            "Could not read",
        ];
        let mut previous = 0;
        for marker in markers {
            let index = rendered
                .find(marker)
                .unwrap_or_else(|| panic!("missing {marker}: {rendered}"));
            assert!(index >= previous, "out of order: {rendered}");
            previous = index;
        }
        assert_eq!(t.kind, TranscriptKind::Coding);
    }
    #[test]
    fn partial_markdown_and_updated_output_remain_visible() {
        let partial = Transcript::from_turns(
            &json!([{"turnId":"one","parts":[{"type":"text","text":"```rust\nlet value ="}]}]),
        )
        .unwrap();
        let completed = Transcript::from_turns(&json!([{"turnId":"one","parts":[{"type":"text","text":"```rust\nlet value = 42;\n```"}]}])).unwrap();
        let state = TranscriptState::default();
        let plain = |t: &Transcript| {
            t.render(&state, 20)
                .text
                .lines
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(plain(&partial).contains("let value ="));
        assert!(plain(&completed).contains("let value = 42;"));
    }
    #[test]
    fn toggle_all_is_reversible() {
        let t = Transcript::from_turns(
            &json!([{"turnId":"a","parts":[{"type":"reasoning","text":"thought"}]}]),
        )
        .unwrap();
        let mut s = TranscriptState::default();
        s.toggle_all();
        assert!(format!("{:?}", t.render(&s, 20).text).contains("thought"));
        s.toggle_all();
        assert!(!format!("{:?}", t.render(&s, 20).text).contains("thought"));
    }
    #[test]
    fn rendered_buffer_preserves_tool_output_and_strips_escape_sequences() {
        use ratatui::{Terminal, backend::TestBackend};
        let t=Transcript::from_turns(&json!([{"turnId":"one","parts":[{"type":"toolCall","callId":"t","name":"diff","status":"completed","output":"--- old\n+++ new\n+added\n\u{1b}[31mred\u{1b}[0m"}]}])).unwrap();
        let mut state = TranscriptState::default();
        state.toggle_all();
        let rendered = t.render(&state, 40);
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(
                    Paragraph::new(rendered.text).wrap(Wrap { trim: false }),
                    f.area(),
                )
            })
            .unwrap();
        let b = terminal.backend().buffer();
        let visible = (0..12)
            .map(|y| (0..40).map(|x| b[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(visible.contains("--- old"));
        assert!(visible.contains("+++ new"));
        assert!(visible.contains("+added"));
        assert!(visible.contains("red"));
        assert!(!visible.contains("[31m"));
    }
}
