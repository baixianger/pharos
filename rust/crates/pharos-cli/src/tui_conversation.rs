use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Paragraph, Wrap},
};
use serde_json::Value;
use std::collections::HashSet;
use unicode_segmentation::UnicodeSegmentation;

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
#[derive(Clone)]
struct Block {
    id: String,
    title: String,
    body: String,
    fold: bool,
    human: bool,
    author: Option<AuthorRef>,
    tool_details: Option<Value>,
    stable_anchor: bool,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct TranscriptState {
    expanded: HashSet<String>,
    all: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthorRef { pub(crate) actor_id: String, pub(crate) kind: String }
pub(crate) struct RenderedTranscript {
    pub text: Text<'static>,
    pub line_count: usize,
    hits: Vec<(usize, usize, String)>,
    authors: Vec<(usize, usize, AuthorRef)>,
    line_starts: Vec<usize>,
    width: u16,
    anchors: Vec<(usize, usize, String)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TranscriptAnchor { pub(crate) block_id: String, pub(crate) within_block_row: usize }

/// Build lightweight text metadata while borrowing cached span strings.
/// The result cannot outlive `source` and preserves all alignment and styles.
pub(crate) fn borrow_text<'a>(source: &'a Text<'_>) -> Text<'a> {
    Text {
        alignment: source.alignment,
        style: source.style,
        lines: source.lines.iter().map(|line| Line {
            style: line.style,
            alignment: line.alignment,
            spans: line.spans.iter().map(|span| Span::styled(span.content.as_ref(), span.style)).collect(),
        }).collect(),
    }
}

/// Derived from active palette; changes when settings preview/save changes it.
pub(crate) fn theme_key() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}{:?}{:?}{:?}{:?}{:?}{:?}", crate::tui_style::base(), crate::tui_style::accent(), crate::tui_style::muted(), crate::tui_style::reasoning(), crate::tui_style::code(), crate::tui_style::user(), crate::tui_style::error()).hash(&mut hash);
    hash.finish()
}

/// A single-scope cache: callers replace on source revision and clear on loss
/// of authority. It never keeps old Sessions or old tenant data after clear.
#[derive(Default)]
pub(crate) struct TranscriptCache {
    transcript: Option<Transcript>,
    layout: Option<std::sync::Arc<RenderedTranscript>>,
    key: Option<(u16, u64, TranscriptState)>,
    blocks: Vec<Option<(u16, u64, bool, RenderedTranscript)>>,
    turn_segments: Option<Vec<TurnSegment>>,
}
struct TurnSegment { id: String, len: usize, revision: Option<u64>, snapshot: Option<Value> }
impl TranscriptCache {
    pub(crate) fn clear(&mut self) { self.transcript = None; self.layout = None; self.key = None; self.blocks.clear(); self.turn_segments = None; }
    pub(crate) fn replace_turns(&mut self, rows: &[Value]) -> Result<(), String> {
        self.replace_turns_cancelable(rows, || false).map(|_| ())
    }
    pub(crate) fn replace_turns_cancelable(&mut self, rows: &[Value], cancelled: impl Fn() -> bool) -> Result<bool, String> {
        self.clear();
        let mut ids = HashSet::new();
        let valid = rows.len() <= 10_000 && rows.iter().all(|row| row.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()).is_some_and(|id| ids.insert(id.to_owned())));
        if !valid { if cancelled() { return Ok(false); } self.transcript = Some(Transcript::from_turn_rows(rows)?); return Ok(true); }
        let mut segments = Vec::with_capacity(rows.len());
        let mut all = Transcript::default(); all.kind = TranscriptKind::Coding;
        for row in rows {
            if cancelled() { return Ok(false); }
            let mut one = Transcript::from_turn_rows(std::slice::from_ref(row))?;
            segments.push(TurnSegment { id: field(row, "turnId").to_owned(), len: one.blocks.len(), revision: None, snapshot: None });
            all.blocks.append(&mut one.blocks);
        }
        if cancelled() { return Ok(false); }
        self.transcript = Some(all); self.turn_segments = Some(segments); Ok(true)
    }
    /// Update one stable turn in place. False asks caller for a full batch
    /// replacement (ambiguous/missing IDs, unsupported state, or bounds).
    pub(crate) fn upsert_turn(&mut self, turn: &Value, revision: u64) -> Result<bool, String> {
        let id = field(turn, "turnId");
        if id.is_empty() { return Ok(false); }
        let Some(segments) = self.turn_segments.as_mut() else { return Ok(false); };
        let Some(transcript) = self.transcript.as_mut() else { return Ok(false); };
        let index = segments.iter().position(|segment| segment.id == id);
        if index.is_none() && segments.len() >= 10_000 { return Ok(false); }
        if let Some(i) = index {
            if let Some(old) = segments[i].revision {
                if revision < old { return Ok(true); }
                if revision == old {
                    return if segments[i].snapshot.as_ref() == Some(turn) { Ok(true) } else { Err("Conflicting turn revision".into()) };
                }
            }
        }
        let mut replacement = Transcript::from_turn_rows(std::slice::from_ref(turn))?;
        let i = index.unwrap_or(segments.len());
        let start = segments.iter().take(i).map(|segment| segment.len).sum::<usize>();
        let old_len = index.map(|_| segments[i].len).unwrap_or(0);
        let new_len = replacement.blocks.len();
        transcript.blocks.splice(start..start+old_len, replacement.blocks.drain(..));
        // If a layout exists, preserve every unaffected block's cached result.
        if !self.blocks.is_empty() {
            self.blocks.splice(start..start+old_len, std::iter::repeat_with(|| None).take(new_len));
        }
        if transcript.blocks.len() > 10_000 { self.blocks.clear(); }
        if index.is_some() { segments[i].len = new_len; segments[i].revision = Some(revision); segments[i].snapshot = Some(turn.clone()); }
        else { segments.push(TurnSegment { id: id.to_owned(), len: new_len, revision: Some(revision), snapshot: Some(turn.clone()) }); }
        self.layout = None; self.key = None;
        Ok(true)
    }
    pub(crate) fn replace_messages(&mut self, rows: &[Value]) -> Result<(), String> {
        self.clear(); self.transcript = Some(Transcript::from_message_rows(rows)?); Ok(())
    }
    pub(crate) fn render(&mut self, state: &TranscriptState, width: u16, theme_key: u64) -> Option<&RenderedTranscript> {
        self.render_cancelable(state, width, theme_key, || false)
    }
    pub(crate) fn render_cancelable(&mut self, state: &TranscriptState, width: u16, theme_key: u64, cancelled: impl Fn() -> bool) -> Option<&RenderedTranscript> {
        let key = (width, theme_key, state.clone());
        if self.key.as_ref() != Some(&key) {
            self.layout = None;
            self.key = None;
            self.layout = self.transcript.as_ref().and_then(|t| {
                // Bound cache metadata; large unusual transcripts fall back to a
                // single layout instead of accumulating an unbounded index.
                if t.blocks.len() > 10_000 { return t.render_cancelable(state, width, &cancelled).map(std::sync::Arc::new); }
                self.blocks.resize_with(t.blocks.len(), || None);
                let mut lines = Vec::new(); let mut hits = Vec::new(); let mut authors = Vec::new(); let mut anchors = Vec::new();
                let mut visual = 0usize; let mut prior_collapsed = false;
                let mut line_starts = vec![0usize];
                for (i, block) in t.blocks.iter().enumerate() {
                    if cancelled() { return None; }
                    let open = block.fold && state.open(&block.id);
                    let collapsed = block.fold && !open;
                    if !lines.is_empty() && !(collapsed && prior_collapsed) { lines.push(Line::default()); visual += 1; line_starts.push(visual); }
                    let refresh = self.blocks[i].as_ref().is_none_or(|(w, theme, was_open, _)| *w != width || *theme != theme_key || *was_open != open);
                    if refresh {
                        let one = Transcript { blocks: vec![block.clone()], kind: t.kind };
                        self.blocks[i] = Some((width, theme_key, open, one.render(state, width)));
                    }
                    let rendered = &self.blocks[i].as_ref().expect("cached block").3;
                    hits.extend(rendered.hits.iter().map(|(a,b,id)| (a+visual,b+visual,id.clone())));
                    authors.extend(rendered.authors.iter().map(|(a,b,author)| (a+visual,b+visual,author.clone())));
                    if block.stable_anchor && rendered.line_count > 0 { anchors.push((visual, visual + rendered.line_count, block.id.clone())); }
                    lines.extend(rendered.text.lines.iter().cloned());
                    line_starts.extend(rendered.line_starts.iter().skip(1).map(|row| visual + row));
                    visual += rendered.line_count; prior_collapsed = collapsed;
                }
                if cancelled() { return None; }
                Some(std::sync::Arc::new(RenderedTranscript { text: Text::from(lines), line_count: visual, hits, authors, line_starts, width: width.max(1), anchors }))
            });
            if self.layout.is_some() { self.key = Some(key); }
        }
        self.layout.as_deref()
    }
    pub(crate) fn prepared_arc(&self) -> Option<std::sync::Arc<RenderedTranscript>> { self.layout.clone() }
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
pub(crate) struct TranscriptViewport<'a> {
    pub(crate) text: Text<'a>,
    pub(crate) scroll: u16,
    pub(crate) line_count: usize,
    pub(crate) prefix_rows: usize,
}

/// Compose independent canonical and transient layouts without rebuilding either.
/// The separator exists only when both layouts contain visible logical lines.
pub(crate) fn combined_viewport<'a>(
    canonical: &'a RenderedTranscript, tail: Option<&'a RenderedTranscript>,
    prefix: &'a [Line<'_>], suffix: &'a [Line<'_>],
    scroll: usize, height: usize, width: u16,
) -> TranscriptViewport<'a> {
    let Some(tail) = tail.filter(|tail| tail.line_count > 0) else {
        return canonical.viewport(prefix, suffix, scroll, height, width);
    };
    assert_eq!(width.max(1), tail.width, "viewport width must match cached layout");
    let prefix_rows: usize = prefix.iter().map(|line| wrapped_rows(line, width)).sum();
    let separator = usize::from(canonical.line_count > 0);
    let tail_start = prefix_rows + canonical.line_count + separator;
    let end = scroll.saturating_add(height);
    let left = canonical.viewport(prefix, &[], scroll, height, width);
    let mut lines = left.text.lines;
    let mut local = left.scroll;
    let mut has_first = !lines.is_empty();
    let sep_row = tail_start.saturating_sub(1);
    if separator != 0 && sep_row >= scroll && sep_row < end {
        if !has_first { local = 0; has_first = true; }
        lines.push(Line::default());
    }
    let right = tail.viewport(&[], suffix, scroll.saturating_sub(tail_start), height, width);
    if end > tail_start && !right.text.lines.is_empty() {
        if !has_first { local = right.scroll; }
        lines.extend(right.text.lines);
    }
    let suffix_rows: usize = suffix.iter().map(|line| wrapped_rows(line, width)).sum();
    TranscriptViewport {
        text: Text { lines, style: canonical.text.style, alignment: canonical.text.alignment },
        scroll: local,
        line_count: tail_start + tail.line_count + suffix_rows,
        prefix_rows,
    }
}

fn borrowed_line<'a>(line: &'a Line<'_>) -> Line<'a> {
    Line { style: line.style, alignment: line.alignment, spans: line.spans.iter().map(|s| Span::styled(s.content.as_ref(), s.style)).collect() }
}
fn wrapped_rows(line: &Line<'_>, width: u16) -> usize {
    Paragraph::new(borrowed_line(line)).wrap(Wrap { trim: false }).line_count(width.max(1)).max(1)
}

impl RenderedTranscript {
    fn new(text: Text<'static>, width: u16, hits: Vec<(usize,usize,String)>, authors: Vec<(usize,usize,AuthorRef)>) -> Self {
        Self::new_with_anchors(text, width, hits, authors, Vec::new())
    }
    fn new_with_anchors(mut text: Text<'static>, width: u16, mut hits: Vec<(usize,usize,String)>, mut authors: Vec<(usize,usize,AuthorRef)>, mut anchors: Vec<(usize,usize,String)>) -> Self {
        let width = width.max(1);
        let mut lines = Vec::new();
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;
        let mut shifts = Vec::new();
        for line in text.lines.drain(..) {
            let old_len = wrapped_rows(&line, width);
            let start = new_pos;
            if old_len > u16::MAX as usize {
                // Extreme lines are hard-broken at grapheme boundaries; all text
                // and span styling remain intact, without u16 scroll overflow.
                let mut chunk = Line { style: line.style, alignment: line.alignment, spans: Vec::new() };
                let mut count = 0usize;
                for span in line.spans {
                    let mut part = String::new();
                    for g in span.content.graphemes(true) {
                        if count == 4096 {
                            if !part.is_empty() { chunk.spans.push(Span::styled(std::mem::take(&mut part), span.style)); }
                            new_pos += wrapped_rows(&chunk, width); lines.push(chunk);
                            chunk = Line { style: line.style, alignment: line.alignment, spans: Vec::new() }; count = 0;
                        }
                        part.push_str(g); count += 1;
                    }
                    if !part.is_empty() { chunk.spans.push(Span::styled(part, span.style)); }
                }
                if !chunk.spans.is_empty() { new_pos += wrapped_rows(&chunk, width); lines.push(chunk); }
            } else { new_pos += old_len; lines.push(line); }
            shifts.push((old_pos, old_pos + old_len, start, new_pos));
            old_pos += old_len;
        }
        let remap = |row: usize| -> usize {
            let i = shifts.partition_point(|&(_, b, _, _)| b < row);
            if let Some(&(a,b,c,d)) = shifts.get(i) {
                if row == b { d } else { c + row.saturating_sub(a).min(d-c) }
            } else { new_pos }
        };
        for (a,b,_) in &mut hits { *a = remap(*a); *b = remap(*b); }
        for (a,b,_) in &mut authors { *a = remap(*a); *b = remap(*b); }
        for (a,b,_) in &mut anchors { *a = remap(*a); *b = remap(*b); }
        text.lines = lines;
        let mut starts = Vec::with_capacity(text.lines.len()+1); starts.push(0usize);
        for line in &text.lines { starts.push(starts.last().copied().unwrap() + wrapped_rows(line, width)); }
        let line_count = *starts.last().unwrap();
        Self { text, line_count, hits, authors, line_starts: starts, width, anchors }
    }
    pub(crate) fn viewport<'a>(&'a self, prefix: &'a [Line<'_>], suffix: &'a [Line<'_>], scroll: usize, height: usize, width: u16) -> TranscriptViewport<'a> {
        assert_eq!(width.max(1), self.width, "viewport width must match cached layout");
        let prefix_rows: usize = prefix.iter().map(|line| wrapped_rows(line, self.width)).sum();
        let suffix_rows: usize = suffix.iter().map(|line| wrapped_rows(line, self.width)).sum();
        let total = prefix_rows + self.line_count + suffix_rows;
        let end = scroll.saturating_add(height).min(total);
        let mut selected = Vec::new(); let mut first_start = None;
        let mut position = 0usize;
        for line in prefix {
            let next = position + wrapped_rows(line, self.width);
            if position < end && next > scroll { first_start.get_or_insert(position); selected.push(borrowed_line(line)); }
            position = next;
        }
        let body_start = prefix_rows;
        if end > body_start && scroll < body_start + self.line_count {
            let start_row = scroll.saturating_sub(body_start);
            let index = self.line_starts.partition_point(|&v| v <= start_row).saturating_sub(1).min(self.text.lines.len());
            for i in index..self.text.lines.len() {
                let start = body_start + self.line_starts[i];
                if start >= end { break; }
                first_start.get_or_insert(start); selected.push(borrowed_line(&self.text.lines[i]));
            }
        }
        position = body_start + self.line_count;
        for line in suffix {
            let next = position + wrapped_rows(line, self.width);
            if position < end && next > scroll { first_start.get_or_insert(position); selected.push(borrowed_line(line)); }
            position = next;
        }
        let local = first_start.map(|start| scroll.saturating_sub(start)).unwrap_or(0);
        TranscriptViewport { text: Text { lines: selected, style: self.text.style, alignment: self.text.alignment }, scroll: u16::try_from(local).expect("bounded transcript line"), line_count: total, prefix_rows }
    }
    pub(crate) fn width(&self) -> u16 { self.width }
    pub(crate) fn anchor_at(&self, visual_row: usize) -> Option<TranscriptAnchor> {
        self.anchors.iter().find(|(start,end,_)| visual_row >= *start && visual_row < *end)
            .map(|(start,_,id)| TranscriptAnchor { block_id: id.clone(), within_block_row: visual_row - start })
    }
    pub(crate) fn resolve_anchor(&self, anchor: &TranscriptAnchor) -> Option<usize> {
        let mut matches = self.anchors.iter().filter(|(_,_,id)| id == &anchor.block_id);
        let (start,end,_) = matches.next()?;
        if matches.next().is_some() { return None; }
        Some(start + anchor.within_block_row.min(end - start - 1))
    }
    pub(crate) fn author_at(&self, visual_row: usize) -> Option<AuthorRef> {
        self.authors.iter().find(|(a,b,_)| visual_row >= *a && visual_row < *b).map(|(_,_,author)| author.clone())
    }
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
        || matches!(kind, "agent" | "assistant" | "superAgent" | "super_agent" | "superagent");
    let fallback = if matches!(kind, "superAgent" | "super_agent" | "superagent") {
        "Super Agent"
    } else if is_agent {
        "Agent"
    } else {
        "Member"
    };
    name.unwrap_or_else(|| fallback.to_owned())
}
/// Format tool details only after the user expands the block.
fn tool_details(p: &Value) -> String {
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
    if let Some(children) = p.pointer("/subagent/children").and_then(Value::as_array) {
        for (index, child) in children.iter().enumerate() {
            if !details.is_empty() { details.push('\n'); }
            let status = child.get("status").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Unknown");
            details.push_str(&format!("Agent {} · {}", index + 1, clean(status)));
            if let Some(message) = child.get("message").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                details.push('\n'); details.push_str(&clean(message));
            }
            details.push('\n');
        }
    }
    clean(&details)
}
fn add(blocks: &mut Vec<Block>, id: String, title: &str, body: &str, fold: bool) {
    blocks.push(Block {
        id,
        title: clean(title),
        body: clean(body),
        fold,
        human: false,
        author: None,
        tool_details: None,
        stable_anchor: true,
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
                    let before = blocks.len();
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
                            let mut title =
                                status.map_or_else(|| name.to_owned(), |s| format!("{name} · {s}"));
                            if let Some(children) = p.pointer("/subagent/children").and_then(Value::as_array).filter(|c| !c.is_empty()) {
                                title.push_str(&format!(" · {} agent{}", children.len(), if children.len() == 1 { "" } else { "s" }));
                                for (i, child) in children.iter().enumerate() {
                                    let state = child.get("status").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Unknown");
                                    title.push_str(&format!(" · Agent {}: {}", i + 1, clean(state)));
                                }
                            }
                            add(&mut blocks, key, &title, "", true);
                            blocks.last_mut().expect("tool block").tool_details = Some(p.clone());
                        }
                        "error" => add(&mut blocks, key, "Error", field(p, "message"), false),
                        "usage" | "step" => {},
                        _ => {
                            let label = field(p, "type");
                            let label = if label.is_empty() { "Event" } else { label };
                            let body: String = p.to_string().chars().take(2048).collect();
                            add(&mut blocks, key, label, &body, true);
                        }
                    }
                    if blocks.len() > before && t.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()).is_none() {
                        blocks.last_mut().expect("new block").stable_anchor = false;
                    }
                }
            } else if let Some(a) = t.get("assistantText").and_then(Value::as_array) {
                for (j, s) in a.iter().enumerate() {
                    if let Some(s) = s.as_str() {
                        add(&mut blocks, format!("{id}:{j}"), "Agent", s, false);
                        if t.get("turnId").and_then(Value::as_str).filter(|id| !id.is_empty()).is_none() { blocks.last_mut().expect("new block").stable_anchor = false; }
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
                let actor_id = field(author, "actorId");
                if !actor_id.is_empty() && !kind.is_empty() { blocks.last_mut().unwrap().author = Some(AuthorRef { actor_id: actor_id.to_owned(), kind: kind.to_owned() }); }
                blocks.last_mut().unwrap().human =
                    matches!(role, "user" | "human") || matches!(kind, "user" | "human");
            }
        }
        Ok(Self {
            blocks,
            kind: TranscriptKind::Chat,
        })
    }
    pub(crate) fn render(&self, state: &TranscriptState, width: u16) -> RenderedTranscript {
        self.render_cancelable(state, width, || false).expect("uncancelled render")
    }
    fn render_cancelable(&self, state: &TranscriptState, width: u16, cancelled: impl Fn() -> bool) -> Option<RenderedTranscript> {
        let mut lines = Vec::new();
        let mut hits = Vec::new();
        let mut authors = Vec::new();
        let mut anchors = Vec::new();
        let mut visual = 0;
        let mut prior_collapsed = false;
        for b in &self.blocks {
            if cancelled() { return None; }
            let collapsed = b.fold && !state.open(&b.id);
            if !lines.is_empty() && !(collapsed && prior_collapsed) {
                lines.push(Line::default());
                visual += 1;
            }
            let block_start = visual;
            let coding_text = self.kind == TranscriptKind::Coding
                && !b.fold
                && matches!(b.title.as_str(), "You" | "Agent");
            let head = if self.kind == TranscriptKind::Chat {
                let shade = if b.human {
                    crate::tui_style::muted()
                } else {
                    match b.title.bytes().fold(0u32, |acc, c| {
                        acc.wrapping_mul(31).wrapping_add(u32::from(c))
                    }) % 3
                    {
                        0 => crate::tui_style::reasoning(),
                        1 => crate::tui_style::accent(),
                        _ => crate::tui_style::user(),
                    }
                };
                let fill = shade.fg.unwrap_or(ratatui::style::Color::Reset);
                let ink = crate::tui_style::base()
                    .bg
                    .unwrap_or(ratatui::style::Color::Reset);
                Some(Line::from(vec![
                    Span::raw("› "),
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
                if let Some(author) = &b.author { authors.push((visual, visual + n, author.clone())); }
                visual += n;
                lines.push(head);
            }
            if !b.fold || state.open(&b.id) {
                let mut body = if b.fold {
                    let details = b.tool_details.as_ref().map(tool_details);
                    details.as_deref().unwrap_or(&b.body)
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
            if b.stable_anchor && visual > block_start { anchors.push((block_start, visual, b.id.clone())); }
            prior_collapsed = collapsed;
        }
        if cancelled() { return None; }
        Some(RenderedTranscript::new_with_anchors(Text::from(lines), width, hits, authors, anchors))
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
        let path = std::env::var("PHAROS_REAL_HISTORY_RESPONSE").expect("real history response path");
        let page: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let turns = page["turns"].as_array().expect("actual Node page");
        let tool_count = turns.iter().flat_map(|t| t["parts"].as_array().into_iter().flatten())
            .filter(|p| p["type"] == "toolCall").count();
        assert!(tool_count > 0, "real Node response has no tools");
        let transcript = Transcript::from_turns(&page["turns"]).unwrap();
        let mut state = TranscriptState::default();
        let collapsed = transcript.render(&state, 100);
        assert!(!collapsed.hits.is_empty());
        let first = &collapsed.hits[0];
        let block = transcript.blocks.iter().find(|b| b.id == first.2).unwrap();
        assert!(block.tool_details.as_ref().is_some_and(|p| !tool_details(p).is_empty()) || !block.body.is_empty(), "real tool has no expandable details");
        assert!(collapsed.toggle_at(first.0, &mut state));
        let expanded = transcript.render(&state, 100);
        assert!(expanded.line_count > collapsed.line_count);
        assert_eq!(transcript.kind, TranscriptKind::Coding);
        eprintln!("real Node history: {} turns, {} tools, expansion passed", turns.len(), tool_count);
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
        assert_eq!(lines[0].spans[0].content, "› ");
        assert_eq!(lines[0].spans[1].content, " Pai ");
        assert!(lines[0].spans[1].style.bg.is_some());
        assert_eq!(lines[1].spans[0].content, "  ");
        let text = format!("{:?}", rendered.text);
        assert!(text.contains(" Nova ") && !text.contains("id1") && !text.contains("id2"));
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
    #[test]
    fn authors_only_match_structured_header_rows() {
        let t=Transcript::from_messages(&json!([{"author":{"actorId":"agent-1","kind":"agent"},"body":"hello"},{"body":"agent-2"}])).unwrap();
        let r=t.render(&TranscriptState::default(),40);
        assert_eq!(r.author_at(0),Some(AuthorRef{actor_id:"agent-1".into(),kind:"agent".into()}));
        assert_eq!(r.author_at(1),None);
        assert!(r.authors.len()==1);
    }
    #[test]
    fn collapsed_tools_have_adjacent_headers_and_accurate_hits() {
        let mut blocks=Vec::new();add(&mut blocks,"1".into(),"Tool one","details",true);add(&mut blocks,"2".into(),"Tool two","details",true);
        let t=Transcript{blocks,kind:TranscriptKind::Coding};let mut state=TranscriptState::default();let r=t.render(&state,40);
        assert_eq!(r.line_count,2);assert_eq!(r.hits[0].0,0);assert_eq!(r.hits[1].0,1);assert!(r.toggle_at(1,&mut state));
        let expanded=t.render(&state,40);assert!(expanded.line_count>2);
    }

    #[test]
    fn cache_tracks_fold_width_theme_and_clears_private_data() {
        let rows = json!([{ "turnId":"x", "parts":[{"type":"toolCall","callId":"a","name":"edit","output":"private"},{"type":"toolCall","callId":"b","name":"run","output":"two"}]}]);
        let mut cache=TranscriptCache::default(); cache.replace_turns(rows.as_array().unwrap()).unwrap();
        let mut state=TranscriptState::default();
        let first=cache.render(&state,40,1).unwrap();assert_eq!(first.line_count,2);assert_eq!(first.hits[1].0,1);
        assert!(first.toggle_at(0,&mut state));
        let expanded=cache.render(&state,40,1).unwrap();assert!(expanded.line_count>2);
        let first_block=&cache.blocks[0].as_ref().unwrap().3 as *const _;
        let second_block=&cache.blocks[1].as_ref().unwrap().3 as *const _;
        cache.render(&state,40,1);assert_eq!(first_block,&cache.blocks[0].as_ref().unwrap().3 as *const _);assert_eq!(second_block,&cache.blocks[1].as_ref().unwrap().3 as *const _);
        cache.render(&state,20,2);assert_eq!(cache.key.as_ref().unwrap().0,20);
        cache.clear();assert!(cache.render(&state,20,2).is_none());assert!(cache.blocks.is_empty());
        cache.replace_messages(&[json!({"body":"new","author":{"actorId":"id","kind":"human"}})]).unwrap();assert!(cache.render(&state,20,2).unwrap().author_at(0).is_some());
    }

    #[test]
    fn borrowed_text_preserves_styles_alignment_and_storage() {
        use ratatui::{buffer::Buffer, layout::{Alignment, Rect}, style::Color, widgets::Widget};
        let source = Text { alignment: Some(Alignment::Center), style: Style::default().fg(Color::Green), lines: vec![Line { alignment: Some(Alignment::Right), style: Style::default().bg(Color::Blue), spans: vec![Span::styled(String::from("中文 emoji 👩‍💻"), Style::default().fg(Color::Red))] }] };
        let borrowed = borrow_text(&source);
        assert_eq!(source, borrowed);
        assert_eq!(source.lines[0].spans[0].content.as_ptr(), borrowed.lines[0].spans[0].content.as_ptr());
        assert!(matches!(borrowed.lines[0].spans[0].content, std::borrow::Cow::Borrowed(_)));
        let area=Rect::new(0,0,20,3); let mut a=Buffer::empty(area); let mut b=Buffer::empty(area);
        Paragraph::new(source.clone()).wrap(Wrap { trim:false }).render(area,&mut a);
        Paragraph::new(borrowed).wrap(Wrap { trim:false }).render(area,&mut b);
        assert_eq!(a,b);
    }

    #[test]
    fn incremental_turn_replaces_once_and_preserves_other_blocks() {
        let rows=vec![json!({"turnId":"one","parts":[{"type":"toolCall","callId":"a","name":"first","output":"old"}]}),json!({"turnId":"two","parts":[{"type":"toolCall","callId":"b","name":"second","output":"kept"}]})];
        let mut cache=TranscriptCache::default(); cache.replace_turns(&rows).unwrap();
        let mut state=TranscriptState::default();let before=cache.render(&state,40,1).unwrap();assert_eq!(before.hits.len(),2);assert!(before.toggle_at(before.hits[1].0,&mut state));
        cache.render(&state,40,1); let old_key=cache.blocks[1].as_ref().unwrap().3.hits[0].2.clone();
        let update=json!({"turnId":"one","parts":[{"type":"text","text":"new"}]});
        assert!(cache.upsert_turn(&update,1).unwrap());assert_eq!(cache.turn_segments.as_ref().unwrap().len(),2);
        assert_eq!(cache.blocks[1].as_ref().unwrap().3.hits[0].2,old_key);
        let rendered=cache.render(&state,40,1).unwrap();assert_eq!(rendered.hits.len(),1);assert!(rendered.text.lines.iter().any(|line|line.to_string().contains("new")));
        assert!(cache.upsert_turn(&update,1).unwrap());
        assert!(cache.upsert_turn(&json!({"turnId":"one","parts":[{"type":"text","text":"stale"}]}),1).is_err());
        assert!(cache.render(&state,40,1).unwrap().text.lines.iter().all(|line|!line.to_string().contains("stale")));
        assert!(cache.upsert_turn(&json!({"turnId":"three","parts":[{"type":"text","text":"last"}]}),2).unwrap());assert_eq!(cache.turn_segments.as_ref().unwrap().len(),3);
        cache.clear();assert!(!cache.upsert_turn(&update,3).unwrap());
    }
    #[test]
    fn incremental_rejects_ambiguous_snapshot() {
        let mut c=TranscriptCache::default();let row=json!({"turnId":"same","parts":[]});c.replace_turns(&[row.clone(),row.clone()]).unwrap();assert!(!c.upsert_turn(&row,1).unwrap());
    }

    #[test]
    fn viewport_matches_full_wrapped_buffer_with_affixes() {
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        let source = Text::from(vec![Line::raw("中文 emoji 👩‍💻 and a long sentence"), Line::raw(""), Line::from(vec![Span::raw("multi "), Span::styled("coloured words", Style::default().add_modifier(Modifier::BOLD))]), Line::raw("last")]);
        for width in [7u16, 12, 25] {
            let rendered = RenderedTranscript::new(source.clone(), width, vec![], vec![]);
            let prefix = vec![Line::raw("notice with a long wrap")];
            let suffix = vec![Line::raw("queue")];
            let mut all = prefix.clone(); all.extend(rendered.text.lines.clone()); all.extend(suffix.clone());
            let total = Paragraph::new(all.clone()).wrap(Wrap { trim: false }).line_count(width);
            assert_eq!(rendered.viewport(&prefix,&suffix,0,0,width).line_count, total);
            for offset in 0..total {
                let area=Rect::new(0,0,width,4); let mut expected=Buffer::empty(area); let mut actual=Buffer::empty(area);
                Paragraph::new(all.clone()).wrap(Wrap { trim: false }).scroll((offset as u16,0)).render(area,&mut expected);
                let view=rendered.viewport(&prefix,&suffix,offset,4,width);
                Paragraph::new(view.text).wrap(Wrap { trim: false }).scroll((view.scroll,0)).render(area,&mut actual);
                assert_eq!(actual, expected, "width {width}, offset {offset}");
            }
        }
    }
    #[test]
    fn extreme_line_preserves_graphemes_and_reaches_deep_rows() {
        let original = "中👩‍💻".repeat(40_000);
        let rendered=RenderedTranscript::new(Text::from(vec![Line::from(Span::styled(original.clone(), Style::default().add_modifier(Modifier::BOLD)))]), 2, vec![], vec![]);
        assert_eq!(rendered.text.lines.iter().map(ToString::to_string).collect::<String>(), original);
        assert!(rendered.line_count > u16::MAX as usize);
        assert!(rendered.text.lines.iter().flat_map(|line| &line.spans).all(|span| span.style.add_modifier.contains(Modifier::BOLD)));
        let view=rendered.viewport(&[],&[],70_000,4,2);
        assert!(!view.text.lines.is_empty());
        assert!(view.scroll < 8192);
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        let line = Line::styled("中文", Style::default().add_modifier(Modifier::BOLD));
        let rendered = RenderedTranscript::new(Text::from(vec![line]), 8, vec![], vec![]);
        let view = rendered.viewport(&[], &[], 0, 1, 8);
        let area = Rect::new(0, 0, 8, 1);
        let mut buffer = Buffer::empty(area);
        Paragraph::new(view.text).wrap(Wrap { trim: false }).scroll((view.scroll, 0)).render(area, &mut buffer);
        assert!(buffer[(0, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn typed_subagents_show_observed_states_without_native_identifiers() {
        let rows = json!([{ "turnId":"one", "parts":[
            {"type":"toolCall","callId":"call", "name":"spawn", "status":"completed", "subagent":{"children":[
                {"nativeSessionId":"private-native-id", "status":"running", "message":"working"},
                {"nativeSessionId":"other-private-id"}] }},
            {"type":"usage","inputTokens":123}, {"type":"step","step":2}
        ]}]);
        let transcript = Transcript::from_turns(&rows).unwrap();
        let mut state = TranscriptState::default();
        let collapsed = transcript.render(&state, 80);
        let compact = collapsed.text.to_string();
        assert!(compact.contains("Done") && compact.contains("Agent 1: running") && compact.contains("Agent 2: Unknown"));
        assert!(!compact.contains("private-native-id") && !compact.contains("inputTokens") && !compact.contains("step"));
        state.toggle_all();
        let expanded = transcript.render(&state, 80).text.to_string();
        assert!(expanded.contains("working") && expanded.contains("Agent 2 · Unknown"));
        assert!(!expanded.contains("private-native-id"));
    }
    #[test]
    fn combined_cache_keeps_wrapped_indexes_from_blocks() {
        let rows = vec![json!({"turnId":"one","parts":[{"type":"text","text":"中文 long text that wraps"},{"type":"toolCall","callId":"a","name":"read","status":"running","output":"more text"}]})];
        let mut cache = TranscriptCache::default(); cache.replace_turns(&rows).unwrap();
        let mut state=TranscriptState::default(); state.toggle_all();
        let rendered=cache.render(&state, 9, 1).unwrap();
        let reference=Paragraph::new(borrow_text(&rendered.text)).wrap(Wrap{trim:false}).line_count(9);
        assert_eq!(rendered.line_count, reference);
        assert_eq!(rendered.line_starts.last().copied(),Some(reference));
    }

    #[test]
    fn combined_viewport_matches_full_layout_across_boundary_and_empty_cases() {
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        let canonical = RenderedTranscript::new(Text::from(vec![Line::raw("First 中文 long line"), Line::raw("second")]), 8, vec![], vec![]);
        let tail = RenderedTranscript::new(Text::from(vec![Line::raw("尾部 👩‍💻 more text")]), 8, vec![], vec![]);
        let empty = RenderedTranscript::new(Text::default(), 8, vec![], vec![]);
        let prefix=vec![Line::raw("notice")]; let suffix=vec![Line::raw("queue end")];
        for (c,t) in [(&canonical,Some(&tail)),(&canonical,None),(&empty,Some(&tail))] {
            let mut all=prefix.clone(); all.extend(c.text.lines.clone());
            if t.is_some_and(|t| t.line_count>0) && c.line_count>0 { all.push(Line::default()); }
            if let Some(t)=t { all.extend(t.text.lines.clone()); } all.extend(suffix.clone());
            let total=Paragraph::new(all.clone()).wrap(Wrap{trim:false}).line_count(8);
            let count=combined_viewport(c,t,&prefix,&suffix,0,0,8);
            assert_eq!(count.line_count,total); assert_eq!(count.prefix_rows,1);
            for offset in 0..total {
                let area=Rect::new(0,0,8,4);let mut expected=Buffer::empty(area);let mut actual=Buffer::empty(area);
                Paragraph::new(all.clone()).wrap(Wrap{trim:false}).scroll((offset as u16,0)).render(area,&mut expected);
                let view=combined_viewport(c,t,&prefix,&suffix,offset,4,8);
                Paragraph::new(view.text).wrap(Wrap{trim:false}).scroll((view.scroll,0)).render(area,&mut actual);
                assert_eq!(actual,expected,"offset {offset}");
            }
        }
    }
    #[test]
    fn transient_replacements_do_not_invalidate_canonical_layout_or_hits() {
        let messages=vec![json!({"id":"m1","body":"hello","author":{"actorId":"real","kind":"human"}})];
        let mut canonical=TranscriptCache::default(); canonical.replace_messages(&messages).unwrap();
        let mut tail=TranscriptCache::default(); let state=TranscriptState::default();
        let original=canonical.render(&state,40,1).unwrap();
        let ptr=original.text.lines[0].spans[0].content.as_ptr();
        let rows=original.line_count;
        assert_eq!(original.author_at(0).unwrap().actor_id,"real");
        for text in ["one","two changed","three"] {
            tail.replace_messages(&[json!({"body":text,"role":"assistant"})]).unwrap();
            let t=tail.render(&state,40,1).unwrap();
            let c=canonical.render(&state,40,1).unwrap();
            assert_eq!(c.text.lines[0].spans[0].content.as_ptr(),ptr);
            assert_eq!(c.line_count,rows); assert_eq!(c.author_at(0).unwrap().actor_id,"real");
            assert_eq!(combined_viewport(c,Some(t),&[],&[],0,5,40).line_count,rows+1+t.line_count);
        }
    }

    #[test]
    fn stream_upsert_keeps_unaffected_block_layout_and_relayout_keeps_parsed_blocks() {
        let rows=vec![json!({"turnId":"one","parts":[{"type":"text","text":"unchanged"}]}),json!({"turnId":"two","parts":[{"type":"text","text":"partial"}]})];
        let mut cache=TranscriptCache::default(); cache.replace_turns(&rows).unwrap();
        let mut state=TranscriptState::default(); cache.render(&state,40,1).unwrap();
        let ptr=cache.blocks[0].as_ref().unwrap().3.text.lines[0].spans[0].content.as_ptr();
        let update=json!({"turnId":"two","parts":[{"type":"text","text":"partial extended"}]});
        assert!(cache.upsert_turn(&update,2).unwrap()); cache.render(&state,40,1).unwrap();
        assert_eq!(ptr,cache.blocks[0].as_ref().unwrap().3.text.lines[0].spans[0].content.as_ptr());
        let parsed=cache.transcript.as_ref().unwrap().blocks[0].body.as_ptr();
        state.toggle_all(); cache.render(&state,60,2).unwrap();
        assert_eq!(parsed,cache.transcript.as_ref().unwrap().blocks[0].body.as_ptr());
    }

    #[test]
    fn block_anchor_survives_history_prepend_append_and_fold() {
        let earlier=json!({"turnId":"old","parts":[{"type":"text","text":"older history"}]});
        let current=json!({"turnId":"current","parts":[{"type":"text","text":"current text"},{"type":"toolCall","callId":"call","name":"read","status":"completed","output":"line one\nline two\nline three"}]});
        let later=json!({"turnId":"new","parts":[{"type":"text","text":"new history"}]});
        let mut state=TranscriptState::default(); state.toggle_all();
        let mut cache=TranscriptCache::default(); cache.replace_turns(&[current.clone()]).unwrap();
        let first=cache.render(&state,40,1).unwrap();
        let range=first.anchors.iter().find(|(_,_,id)| id.contains("call")).unwrap();
        let anchor=first.anchor_at(range.0+1).unwrap();
        cache.replace_turns(&[earlier,current,later]).unwrap();
        let updated=cache.render(&state,40,1).unwrap();
        let location=updated.resolve_anchor(&anchor).unwrap();
        assert_eq!(updated.anchor_at(location),Some(anchor.clone()));
        state.toggle_all(); let folded=cache.render(&state,40,1).unwrap();
        let location=folded.resolve_anchor(&anchor).unwrap();
        assert_eq!(folded.anchor_at(location).unwrap().block_id,anchor.block_id);
        assert_eq!(folded.anchor_at(location).unwrap().within_block_row,0);
        cache.replace_turns(&[]).unwrap(); assert!(cache.render(&state,40,1).unwrap().resolve_anchor(&anchor).is_none());
    }
    #[test]
    fn missing_or_duplicate_turn_identity_never_anchors() {
        let mut cache=TranscriptCache::default(); cache.replace_turns(&[json!({"parts":[{"type":"text","text":"no id"}]})]).unwrap();
        let state=TranscriptState::default(); assert!(cache.render(&state,40,1).unwrap().anchor_at(0).is_none());
        let row=json!({"turnId":"same","parts":[{"type":"text","text":"one"}]});
        cache.replace_turns(&[row.clone(),row]).unwrap();
        let rendered=cache.render(&state,40,1).unwrap(); let anchor=rendered.anchor_at(0).unwrap();
        assert!(rendered.resolve_anchor(&anchor).is_none());
    }

    #[test]
    fn cancelled_block_layout_does_not_publish_partial_key() {
        use std::cell::Cell;
        let rows: Vec<_>=(0..8).map(|i|json!({"turnId":format!("turn-{i}"),"parts":[{"type":"text","text":format!("item {i}")}]})).collect();
        let mut cache=TranscriptCache::default(); cache.replace_turns(&rows).unwrap();
        let calls=Cell::new(0); let state=TranscriptState::default();
        assert!(cache.render_cancelable(&state,40,1,|| { let n=calls.get()+1; calls.set(n); n>=4 }).is_none());
        assert!(cache.prepared_arc().is_none()); assert!(cache.key.is_none());
        assert!(cache.render(&state,40,1).unwrap().text.to_string().contains("item 7"));
    }

}
