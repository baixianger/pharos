//! Formatting for local and Server machine usage snapshots.
use pharos_protocol::session_intent::{MachineObservation, MachineUsageSnapshot};
use serde_json::Value;

// A value from a provider or machine name is data, never terminal control.
fn safe(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let compact = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        "—".into()
    } else {
        compact.chars().take(160).collect()
    }
}
fn optional(value: Option<&str>) -> String {
    value.map(safe).unwrap_or_else(|| "—".into())
}
#[derive(Clone, Debug)]
pub(crate) enum UsageRow {
    Text(String),
    Metric {
        label: String,
        ratio: f64,
        value: String,
    },
}
fn metric(label: String, value: Option<f64>, quota: bool, detail: String) -> UsageRow {
    match value.filter(|v| v.is_finite() && *v >= 0.0 && (quota || *v <= 100.0)) {
        Some(value) => UsageRow::Metric {
            label,
            ratio: (value / 100.0).min(1.0),
            value: format!("{value:.1}%{detail}"),
        },
        None => UsageRow::Text(format!("{label} —{detail}")),
    }
}
fn number(value: Option<f64>) -> String {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "—".into())
}
fn bytes(value: Option<u64>) -> String {
    value
        .map(|v| format!("{:.1} GiB", v as f64 / 1_073_741_824.0))
        .unwrap_or_else(|| "—".into())
}
fn observation(value: Option<&MachineObservation>) -> String {
    match value {
        Some(o) => format!(
            "{} · {} · {}",
            safe(&o.status),
            safe(&o.source),
            optional(o.sampled_at.as_deref())
        ),
        None => "unknown · — · —".into(),
    }
}
fn raw_observation(value: Option<&Value>) -> Option<String> {
    let o = value?.as_object()?;
    Some(format!(
        "{} · {} · {}",
        optional(o.get("status").and_then(Value::as_str)),
        optional(o.get("source").and_then(Value::as_str)),
        optional(o.get("sampledAt").and_then(Value::as_str))
    ))
}

/// Render an owner or Server snapshot; no network, storage, or refresh occurs here.
pub(crate) fn usage_rows(machine_name: &str, value: &Value) -> Result<Vec<UsageRow>, String> {
    let snapshot: MachineUsageSnapshot = serde_json::from_value(value.clone())
        .map_err(|_| "Invalid machine usage response".to_owned())?;
    let mut rows = vec![
        UsageRow::Text(format!(
            "Machine: {} · {}",
            safe(machine_name),
            if snapshot.reachable {
                "reachable"
            } else {
                "unreachable"
            }
        )),
        UsageRow::Text(format!(
            "Observation: {}",
            observation(snapshot.observation.as_ref())
        )),
    ];
    if let Some(stale) = value.get("transportStale").and_then(Value::as_bool) {
        rows.push(UsageRow::Text(format!(
            "Transport: {}",
            if stale { "stale" } else { "current" }
        )));
    }
    if let Some(source) = raw_observation(value.get("sourceObservation")) {
        rows.push(UsageRow::Text(format!("Source observation: {source}")));
    }
    if let Some(m) = snapshot.system_metrics.as_ref() {
        rows.push(UsageRow::Text(format!(
            "Hardware: {} · sampled {}",
            observation(m.observation.as_ref()),
            optional(m.sampled_at.as_deref())
        )));
        if let Some(source) = raw_observation(
            value
                .get("systemMetrics")
                .and_then(|v| v.get("sourceObservation")),
        ) {
            rows.push(UsageRow::Text(format!("Hardware source: {source}")));
        }
        let window = m
            .cpu_sample_window_ms
            .filter(|ms| (1..=60_000).contains(ms))
            .map(|ms| format!("{ms} ms"))
            .unwrap_or_else(|| "—".into());
        rows.push(metric(
            "CPU".into(),
            m.cpu_percent,
            false,
            format!(" · window {window}"),
        ));
        rows.push(metric("GPU".into(), m.gpu_percent, false, String::new()));
        rows.push(metric(
            "RAM".into(),
            m.memory_percent,
            false,
            format!(
                " · {} / {}",
                bytes(m.memory_used_bytes),
                bytes(m.memory_total_bytes)
            ),
        ));
        rows.push(metric(
            "Disk".into(),
            m.disk_percent,
            false,
            format!(
                " · {} / {}",
                bytes(m.disk_used_bytes),
                bytes(m.disk_total_bytes)
            ),
        ));
    } else {
        for line in [
            "Hardware: unknown · sampled —",
            "CPU — · window —",
            "GPU —",
            "RAM — · — / —",
            "Disk — · — / —",
        ] {
            rows.push(UsageRow::Text(line.into()));
        }
    }
    for provider in &snapshot.providers {
        rows.push(UsageRow::Text(format!(
            "Provider: {} · {} · {}",
            safe(&provider.name),
            safe(&provider.status),
            observation(provider.observation.as_ref())
        )));
        for window in &provider.windows {
            let mut detail = String::new();
            if window.used_amount.is_some() || window.limit_amount.is_some() {
                detail.push_str(&format!(
                    " · {} / {} {}",
                    number(window.used_amount),
                    number(window.limit_amount),
                    optional(window.unit.as_deref())
                ));
            }
            if let Some(reset) = window.resets_at.as_deref() {
                detail.push_str(&format!(" · resets {}", safe(reset)));
            }
            let label = format!("  {}:", safe(&window.label));
            rows.push(if window.unlimited == Some(true) {
                UsageRow::Text(format!("{label} unlimited{detail}"))
            } else {
                metric(label, window.used_percent, true, detail)
            });
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn snapshot() -> Value {
        json!({"machineId":"local","displayName":"Node","reachable":true,"updatedAt":"2026-01-01T00:00:00Z","providers":[]})
    }
    fn text(rows: &[UsageRow]) -> String {
        rows.iter()
            .filter_map(|r| match r {
                UsageRow::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    #[test]
    fn absent_metrics_are_not_zero() {
        let rows = usage_rows("Laptop", &snapshot()).unwrap();
        let t = text(&rows);
        assert!(t.contains("CPU — · window —") && t.contains("GPU —"));
        assert!(!t.contains("0.0%"));
    }
    #[test]
    fn keeps_stale_transport_and_original_source() {
        let mut v = snapshot();
        v["transportStale"] = json!(true);
        v["sourceObservation"] =
            json!({"status":"partial","source":"node","sampledAt":"2026-01-01"});
        v["observation"] = json!({"status":"stale","source":"server_mirror"});
        let t = text(&usage_rows("Laptop", &v).unwrap());
        assert!(
            t.contains("Transport: stale")
                && t.contains("partial · node · 2026-01-01")
                && t.contains("stale · server_mirror")
        );
    }
    #[test]
    fn validates_percentages_without_fabrication() {
        let mut v = snapshot();
        v["systemMetrics"] =
            json!({"cpuPercent":101.0,"gpuPercent":0.0,"memoryPercent":-1.0,"diskPercent":100.0});
        let rows = usage_rows("Laptop", &v).unwrap();
        assert!(text(&rows).contains("CPU — · window —"));
        assert!(
            rows.iter().any(
                |r| matches!(r, UsageRow::Metric{label,ratio,..} if label=="GPU" && *ratio==0.0)
            )
        );
        assert!(rows.iter().any(
            |r| matches!(r, UsageRow::Metric{label,ratio,..} if label=="Disk" && *ratio==1.0)
        ));
    }
    #[test]
    fn quota_overage_and_cpu_window_remain_visible() {
        let mut v = snapshot();
        v["systemMetrics"] = json!({"cpuPercent":42.0,"cpuSampleWindowMs":1200});
        v["providers"] = json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"Month","usedPercent":125.0}]}]);
        let rows = usage_rows("Laptop", &v).unwrap();
        assert!(rows.iter().any(|r| matches!(r,UsageRow::Metric{label,value,..} if label=="CPU" && value.contains("42.0% · window 1200 ms"))));
        assert!(rows.iter().any(|r| matches!(r,UsageRow::Metric{label,ratio,value} if label.contains("Month") && *ratio==1.0 && value.contains("125.0%"))));
    }
    #[test]
    fn unknown_invalid_and_unlimited_do_not_draw_false_bars() {
        for v in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(matches!(
                metric("x".into(), Some(v), true, String::new()),
                UsageRow::Text(_)
            ));
        }
        assert!(matches!(
            metric("x".into(), Some(101.0), false, String::new()),
            UsageRow::Text(_)
        ));
        let mut v = snapshot();
        v["providers"] = json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"Unlimited","unlimited":true,"usedPercent":0.0}]}]);
        let rows = usage_rows("Laptop", &v).unwrap();
        assert!(text(&rows).contains("Unlimited: unlimited"));
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r,UsageRow::Metric{label,..} if label.contains("Unlimited")))
        );
    }
    #[test]
    fn provider_text_cannot_inject_terminal_controls() {
        let mut v = snapshot();
        v["providers"] = json!([{"id":"p","name":"Bad\u{001b}[31m\nInjected\u{202e}","installed":true,"status":"stale","windows":[{"label":"week\rnext","usedPercent":5.0}]}]);
        let rows = usage_rows("a\u{1b}[2J", &v).unwrap();
        for row in rows {
            let parts: Vec<&str> = match &row {
                UsageRow::Text(t) => vec![t],
                UsageRow::Metric { label, value, .. } => vec![label, value],
            };
            assert!(parts.iter().all(|s| {
                !s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
            }));
        }
    }
}

// Machine content is laid out in a virtual buffer so scrolling operates in
// display rows even when provider cards reflow after a resize.
const PROVIDER_WIDTH: u16 = 28;
const PROVIDER_GAP: u16 = 2;
const PROVIDER_PADDING: u16 = 2;

fn provider_columns(width: u16) -> usize {
    if width >= PROVIDER_WIDTH * 2 + PROVIDER_GAP {
        2
    } else {
        1
    }
}
fn provider_title(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("codex") { "Codex".into() }
    else if lower.starts_with("claude") { "Claude Code".into() }
    else if lower == "dsh" || lower.starts_with("deepseek") { "DSH".into() }
    else if lower == "agy" || lower.starts_with("antigravity") { "Antigravity".into() }
    else { name.into() }
}
fn hardware_columns(width: u16) -> usize { if width >= 64 { 4 } else if width >= 32 { 2 } else { 1 } }
fn hardware_rows(width: u16) -> usize { 4usize.div_ceil(hardware_columns(width)) * 2 }
fn provider_card_width(width: u16) -> u16 { if provider_columns(width) == 2 { width.saturating_sub(PROVIDER_GAP) / 2 } else { width } }
/// Reserved terminal cell for a future capability-checked provider image; the name is always rendered as fallback.
pub(crate) fn provider_logo_rect(card: ratatui::layout::Rect) -> ratatui::layout::Rect {
    ratatui::layout::Rect::new(card.x.saturating_add(PROVIDER_PADDING),card.y.saturating_add(1),u16::from(card.width > PROVIDER_PADDING * 2),u16::from(card.height > 2))
}

struct MachineGroups<'a> {
    metadata: Vec<&'a str>,
    hardware: [Option<(&'a str, Option<f64>, &'a str)>; 4],
    providers: Vec<(&'a str, Vec<&'a UsageRow>)>,
}

fn groups(rows: &[UsageRow]) -> MachineGroups<'_> {
    let mut result = MachineGroups {
        metadata: Vec::new(),
        hardware: [None; 4],
        providers: Vec::new(),
    };
    for row in rows {
        match row {
            UsageRow::Text(s) if s.starts_with("Provider: ") => {
                result.providers.push((s, Vec::new()))
            }
            UsageRow::Metric {
                label,
                ratio,
                value,
            } if ["CPU", "GPU", "RAM", "Disk"].contains(&label.as_str())
                && result.providers.is_empty() =>
            {
                let index = ["CPU", "GPU", "RAM", "Disk"]
                    .iter()
                    .position(|v| *v == label)
                    .unwrap();
                result.hardware[index] = Some((label, Some(*ratio), value));
            }
            UsageRow::Text(s)
                if result.providers.is_empty()
                    && ["CPU ", "GPU ", "RAM ", "Disk "]
                        .iter()
                        .any(|prefix| s.starts_with(prefix)) =>
            {
                let index = ["CPU ", "GPU ", "RAM ", "Disk "]
                    .iter()
                    .position(|prefix| s.starts_with(prefix))
                    .unwrap();
                result.hardware[index] = Some((
                    ["CPU", "GPU", "RAM", "Disk"][index],
                    None,
                    s.split_once(' ').map(|(_, v)| v).unwrap_or("—"),
                ));
            }
            _ if !result.providers.is_empty() => result.providers.last_mut().unwrap().1.push(row),
            UsageRow::Text(s) => result.metadata.push(s),
            _ => {}
        }
    }
    result
}

fn reset_label(raw: &str) -> String {
    format!("Resets {}", crate::tui_status::reset_time(Some(raw)))
}

fn quota_parts(row: &UsageRow) -> (String, String, Option<f64>, Option<String>) {
    let (label, body, ratio) = match row {
        UsageRow::Metric {
            label,
            ratio,
            value,
        } => (
            label.trim().trim_end_matches(':').to_owned(),
            value.as_str(),
            Some(*ratio),
        ),
        UsageRow::Text(text) => {
            let (label, value) = text.trim().split_once(':').unwrap_or((text.trim(), "—"));
            (label.to_owned(), value.trim(), None)
        }
    };
    let value = body.split(" · ").next().unwrap_or("—").trim();
    let status = if value.ends_with('%') {
        format!("{value} used")
    } else {
        value.to_owned()
    };
    let reset = body.split(" · resets ").nth(1).map(reset_label);
    (label, status, ratio, reset)
}

fn quota_bar(ratio: f64, width: u16) -> (String, String) {
    let filled = ((ratio.clamp(0.0, 1.0) * f64::from(width)).round() as u16).min(width);
    (
        "⣿".repeat(usize::from(filled)),
        "⠄".repeat(usize::from(width - filled)),
    )
}

fn wrapped_rows(text: &str, width: u16) -> u16 {
    if width == 0 {
        return 0;
    }
    ratatui::widgets::Paragraph::new(text)
        .wrap(ratatui::widgets::Wrap { trim: false })
        .line_count(width)
        .min(u16::MAX as usize) as u16
}

fn provider_rows(windows: &[&UsageRow], width: u16) -> u16 {
    let inner = width.saturating_sub(PROVIDER_PADDING * 2);
    3u16.saturating_add(
        windows
            .iter()
            .map(|r| {
                let (_, _, _, reset) = quota_parts(r);
                2u16.saturating_add(
                    reset
                        .as_deref()
                        .map(|s| wrapped_rows(s, inner))
                        .unwrap_or(0),
                )
            })
            .fold(0u16, u16::saturating_add),
    )
}

fn detail_text(rows: &[UsageRow]) -> String {
    rows.iter()
        .map(|row| match row {
            UsageRow::Text(text) => text.clone(),
            UsageRow::Metric { label, value, .. } => format!("{label} {value}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// A single machine-level signal, derived only from observed status fields.
fn summary_status(groups: &MachineGroups<'_>) -> Option<&'static str> {
    if groups
        .metadata
        .iter()
        .any(|line| line.starts_with("Machine: ") && line.ends_with(" · unreachable"))
    {
        return Some("Unavailable");
    }
    let states = groups
        .metadata
        .iter()
        .filter_map(|line| {
            ["Hardware: ", "Hardware source: ", "Transport: "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .and_then(|v| v.split(" · ").next())
        });
    let statuses: Vec<&str> = states.collect();
    if statuses.iter().any(|s| s.eq_ignore_ascii_case("stale")) {
        Some("Stale")
    } else if statuses
        .iter()
        .any(|s| s.eq_ignore_ascii_case("unavailable") || s.eq_ignore_ascii_case("unknown"))
    {
        Some("Unavailable")
    } else {
        None
    }
}

/// Total rendered rows for the current width, used to clamp the owning view's scroll.
pub(crate) fn usage_height(rows: &[UsageRow], width: u16, details: bool) -> usize {
    let g = groups(rows);
    let columns = provider_columns(width);
    let cards: usize = g
        .providers
        .chunks(columns)
        .map(|chunk| {
            chunk
                .iter()
                .map(|(_, w)| usize::from(provider_rows(w, provider_card_width(width))))
                .max()
                .unwrap_or(0)
                + 1
        })
        .sum();
    let detail_rows = if details && width > 0 {
        ratatui::widgets::Paragraph::new(detail_text(rows))
            .wrap(ratatui::widgets::Wrap { trim: false })
            .line_count(width)
            + 2
    } else {
        0
    };
    usize::from(summary_status(&g).is_some()) + hardware_rows(width) + 1 + cards + detail_rows
}

/// Visible provider logo slots in terminal coordinates; callers must manage image lifecycle.
pub(crate) fn visible_provider_logo_slots(rows: &[UsageRow], area: ratatui::layout::Rect, scroll: u16) -> Vec<(String, ratatui::layout::Rect)> {
    let g=groups(rows); let columns=provider_columns(area.width); let card_width=provider_card_width(area.width);
    let mut y=(usize::from(summary_status(&g).is_some()) + 1 + hardware_rows(area.width)).min(u16::MAX as usize) as u16;
    let mut slots=Vec::new();
    for chunk in g.providers.chunks(columns) {
        let height=chunk.iter().map(|(_,windows)|provider_rows(windows,card_width)).max().unwrap_or(0);
        for (i,(heading,_)) in chunk.iter().enumerate() {
            let x=(i as u16).saturating_mul(card_width+PROVIDER_GAP);
            let slot=provider_logo_rect(ratatui::layout::Rect::new(x,y,card_width,height));
            if slot.width>0 && slot.height>0 && slot.y>=scroll && slot.y-scroll<area.height && slot.x<area.width {
                let name=heading.trim_start_matches("Provider: ").split(" · ").next().unwrap_or("");
                slots.push((name.to_owned(),ratatui::layout::Rect::new(area.x+slot.x,area.y+slot.y-scroll,1,1)));
            }
        } y=y.saturating_add(height.saturating_add(1));
    } slots
}

/// Draw hardware and provider quotas from already-sanitized snapshot rows.
pub(crate) fn draw_usage(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    rows: &[UsageRow],
    scroll: u16,
    details: bool,
) -> usize {
    use ratatui::{
        buffer::Buffer,
        layout::Rect,
        widgets::{Block, Paragraph, Widget},
    };
    let total = usage_height(rows, area.width, details);
    if area.width == 0 || area.height == 0 {
        return total;
    }
    let height = total.min(u16::MAX as usize) as u16;
    let mut buf = Buffer::empty(Rect::new(0, 0, area.width, height));
    // This buffer replaces the destination cells, so inherit the active theme
    // rather than resetting their background to the terminal default.
    buf.set_style(buf.area, crate::tui_style::base());
    let g = groups(rows);
    let hardware_height = (usize::from(summary_status(&g).is_some()) + 1 + hardware_rows(area.width)).min(usize::from(height)) as u16;
    buf.set_style(Rect::new(0, 0, area.width, hardware_height), crate::tui_style::surface());
    let mut y = 0u16;
    if let Some(line) = summary_status(&g) {
        let updated = g.metadata.iter().find_map(|line| {
            line.strip_prefix("Observation: ")
                .and_then(|v| v.rsplit(" · ").next())
        });
        let relative = crate::tui_status::relative_time(updated);
        let display = if relative == "—" {
            line.to_string()
        } else {
            format!("{line} · {relative}")
        };
        Paragraph::new(display)
            .style(crate::tui_style::muted())
            .render(Rect::new(0, y, area.width, 1), &mut buf);
        y = y.saturating_add(1);
    }
    y = y.saturating_add(1);
    let hardware_columns = hardware_columns(area.width);
    let col = (usize::from(area.width) / hardware_columns) as u16;
    for (i, name) in ["CPU", "GPU", "RAM", "Disk"].iter().enumerate() {
        let x = col.saturating_mul((i % hardware_columns) as u16);
        let line = y.saturating_add(((i / hardware_columns) * 2) as u16);
        let width = if i % hardware_columns == hardware_columns - 1 { area.width.saturating_sub(x) } else { col };
        if width == 0 { continue; }
        let (ratio, value) = match g.hardware[i] { Some((_, ratio, value)) => (ratio,value), None => (None,"—") };
        let value = value.split('·').next().unwrap_or("—").trim();
        Paragraph::new(*name).render(Rect::new(x,line,width,1),&mut buf);
        let value_width=ratatui::text::Span::raw(value).width().min(u16::MAX as usize) as u16;
        Paragraph::new(value).render(Rect::new(x,line+1,width,1),&mut buf);
        if let Some(ratio)=ratio {
            let start=value_width.saturating_add(1);let bar_width=width.saturating_sub(start).min(8);
            let (filled,empty)=quota_bar(ratio,bar_width);
            let spans=ratatui::text::Line::from(vec![ratatui::text::Span::styled(filled,crate::tui_style::accent()),ratatui::text::Span::styled(empty,crate::tui_style::muted())]);
            Paragraph::new(vec![spans.clone(), spans]).render(Rect::new(x.saturating_add(start.min(width)),line,bar_width,2),&mut buf);
        }
    }
    y = y.saturating_add(hardware_rows(area.width).min(u16::MAX as usize) as u16);
    let columns = provider_columns(area.width);
    for chunk in g.providers.chunks(columns) {
        let chunk_height = chunk
            .iter()
            .map(|(_, w)| provider_rows(w, provider_card_width(area.width)))
            .max()
            .unwrap_or(0);
        for (i, (heading, windows)) in chunk.iter().enumerate() {
            let card_width = provider_card_width(area.width);
            let x = (i as u16).saturating_mul(card_width + PROVIDER_GAP);
            let width = if columns == 2 && i == 1 { area.width.saturating_sub(x) } else { card_width.min(area.width.saturating_sub(x)) };
            if width == 0 {
                continue;
            }
            let card = Rect::new(x, y, width, chunk_height);
            Block::default()
                .style(crate::tui_style::surface())
                .render(card, &mut buf);
            let mut cy = y.saturating_add(1);
            let inner = width.saturating_sub(PROVIDER_PADDING * 2);
            if inner == 0 {
                continue;
            }
            let mut heading_parts = heading.trim_start_matches("Provider: ").split(" · ");
            let heading = format!(
                "{} · {}",
                provider_title(heading_parts.next().unwrap_or("—")),
                heading_parts.next().unwrap_or("—")
            );
            let logo = provider_logo_rect(card);
            let heading_x = logo.right().saturating_add(u16::from(logo.width > 0));
            Paragraph::new(heading)
                .style(crate::tui_style::accent())
                .render(Rect::new(heading_x, cy, inner.saturating_sub(heading_x.saturating_sub(x + PROVIDER_PADDING)), 1), &mut buf);
            cy += 1;
            for row in windows {
                let (label, status, ratio, reset) = quota_parts(row);
                Paragraph::new(label)
                    .render(Rect::new(x + PROVIDER_PADDING, cy, inner, 1), &mut buf);
                cy += 1;
                let value_width = ratatui::text::Span::raw(status.clone())
                    .width()
                    .min(u16::MAX as usize) as u16;
                if let Some(ratio) = ratio {
                    let bar_width = inner.saturating_sub(value_width.saturating_add(1)).min(12);
                    let (filled, empty) = quota_bar(ratio, bar_width);
                    let mut spans = vec![
                        ratatui::text::Span::styled(filled, crate::tui_style::accent()),
                        ratatui::text::Span::styled(empty, crate::tui_style::muted()),
                    ];
                    if bar_width > 0 {
                        spans.push(ratatui::text::Span::raw(" "));
                    }
                    spans.push(ratatui::text::Span::raw(status));
                    Paragraph::new(ratatui::text::Line::from(spans))
                        .render(Rect::new(x + PROVIDER_PADDING, cy, inner, 1), &mut buf);
                } else {
                    Paragraph::new(status)
                        .render(Rect::new(x + PROVIDER_PADDING, cy, inner, 1), &mut buf);
                }
                cy += 1;
                if let Some(reset) = reset {
                    let lines = wrapped_rows(&reset, inner);
                    Paragraph::new(reset)
                        .style(crate::tui_style::muted())
                        .wrap(ratatui::widgets::Wrap { trim: false })
                        .render(Rect::new(x + PROVIDER_PADDING, cy, inner, lines), &mut buf);
                    cy = cy.saturating_add(lines);
                }
            }
        }
        y = y.saturating_add(chunk_height.saturating_add(1));
    }
    if details && y < height {
        Paragraph::new("Details")
            .style(crate::tui_style::accent())
            .render(Rect::new(0, y, area.width, 1), &mut buf);
        y = y.saturating_add(1);
        Paragraph::new(detail_text(rows))
            .wrap(ratatui::widgets::Wrap { trim: false })
            .render(
                Rect::new(0, y, area.width, height.saturating_sub(y)),
                &mut buf,
            );
    }
    let target = frame.buffer_mut();
    for row in 0..area.height {
        let from_y = scroll.saturating_add(row);
        if from_y >= height {
            break;
        }
        for x in 0..area.width {
            if let (Some(source), Some(dest)) = (
                buf.cell((x, from_y)),
                target.cell_mut((area.x + x, area.y + row)),
            ) {
                *dest = source.clone();
            }
        }
    }
    total
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn virtual_dashboard_preserves_the_active_theme_background() {
        crate::tui_style::configure(Some("latte")).unwrap();
        let base = crate::tui_style::base().bg.unwrap();
        let surface = crate::tui_style::surface().bg.unwrap();
        assert_ne!(base, surface, "fixture must distinguish the two surfaces");
        let rows = vec![
            UsageRow::Metric { label: "CPU".into(), ratio: 0.5, value: "50%".into() },
            UsageRow::Text("Provider: Codex · connected".into()),
            UsageRow::Text("Provider: Claude · connected".into()),
        ];
        let width = 80;
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal.draw(|frame| { draw_usage(frame, frame.area(), &rows, 0, false); }).unwrap();
        let buffer = terminal.backend().buffer();
        let card_y = (usize::from(summary_status(&groups(&rows)).is_some()) + 1 + hardware_rows(width)) as u16;
        let gap_x = provider_card_width(width);
        assert_eq!(buffer[(1, 1)].bg, surface, "hardware shares the heading surface");
        assert_eq!(buffer[(1, card_y)].bg, surface, "provider card uses a surface");
        assert_eq!(buffer[(width-1, card_y)].bg, surface, "second provider card uses a surface");
        assert_eq!(buffer[(gap_x, card_y)].bg, base, "gap between provider cards stays base");
        crate::tui_style::configure(Some("mocha")).unwrap();
    }

    #[test]
    fn details_retain_hardware_and_provider_facts() {
        let rows = vec![
            UsageRow::Metric {
                label: "CPU".into(),
                ratio: 0.4,
                value: "40.0% · window 1200 ms".into(),
            },
            UsageRow::Metric {
                label: "RAM".into(),
                ratio: 0.5,
                value: "50.0% · 8.0 GiB / 16.0 GiB".into(),
            },
            UsageRow::Text("Provider: A · stale · node · 2026-01-01".into()),
            UsageRow::Metric {
                label: "Week:".into(),
                ratio: 1.0,
                value: "125.0% · resets 2026-01-08".into(),
            },
        ];
        let text = detail_text(&rows);
        for fact in [
            "window 1200 ms",
            "8.0 GiB / 16.0 GiB",
            "stale · node · 2026-01-01",
            "resets 2026-01-08",
        ] {
            assert!(text.contains(fact));
        }
        assert!(usage_height(&rows, 28, true) > usage_height(&rows, 28, false));
    }
    #[test]
    fn quota_cards_keep_reset_and_bound_dotted_bar() {
        for (ratio, expected) in [(0.0, 0), (1.0, 22), (1.25, 22)] {
            let (on, off) = quota_bar(ratio, 22);
            assert_eq!(on.chars().count(), expected);
            assert_eq!(on.chars().count() + off.chars().count(), 22);
        }
        assert_eq!(ratatui::text::Span::raw("⣿").width(), 1);
        assert_eq!(ratatui::text::Span::raw("⠄").width(), 1);
        let row = UsageRow::Metric {
            label: "  Weekly:".into(),
            ratio: 1.0,
            value: "125.0% · resets 2026-01-08T12:30:00Z".into(),
        };
        let (label, status, ratio, reset) = quota_parts(&row);
        assert_eq!(
            (label.as_str(), status.as_str(), ratio),
            ("Weekly", "125.0% used", Some(1.0))
        );
        assert!(reset.as_deref().unwrap().starts_with("Resets "));
        assert!(!reset.as_deref().unwrap().contains("2026-01-08T"));
        assert!(wrapped_rows(reset.as_deref().unwrap(), 10) > 1);
        let unknown = UsageRow::Text("  Weekly: — · resets invalid".into());
        let (_, status, ratio, reset) = quota_parts(&unknown);
        assert_eq!(status, "—");
        assert!(ratio.is_none());
        assert_eq!(reset.as_deref(), Some("Resets —"));
        let unlimited = UsageRow::Text("  Weekly: unlimited".into());
        assert_eq!(quota_parts(&unlimited).1, "unlimited");
    }
    #[test]
    fn reset_is_localized_without_losing_raw_details() {
        let input = "2026-12-06T18:20:30+01:00";
        assert_eq!(
            reset_label(input),
            format!("Resets {}", crate::tui_status::reset_time(Some(input)))
        );
        assert_eq!(reset_label("2026-12-06T18:20:30-00:00"), "Resets —");
        assert_eq!(reset_label("invalid reset"), "Resets —");
        let row = UsageRow::Text(format!("Week: — · resets {input}"));
        assert!(detail_text(&[row]).contains(input));
    }
    #[test]
    fn quota_reset_is_readable_on_narrow_card() {
        let rows = vec![
            UsageRow::Text("Provider: Claude · connected · fresh · local · now".into()),
            UsageRow::Metric {
                label: "  Weekly:".into(),
                ratio: 0.5,
                value: "50.0% · resets 2026-01-08T12:30:00Z".into(),
            },
        ];
        for width in [20, 28, 80] {
            let mut terminal = Terminal::new(TestBackend::new(width, 40)).unwrap();
            terminal
                .draw(|f| {
                    let area = f.area();
                    draw_usage(f, area, &rows, 0, false);
                })
                .unwrap();
            let rendered = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(rendered.contains("Weekly"));
            assert!(rendered.contains("50.0% used"));
            assert!(rendered.contains("Resets"));
            assert!(rendered.contains("⣿"));
        }
    }
    #[test]
    fn provider_surfaces_keep_padding_and_a_clear_gap() {
        crate::tui_style::configure(Some("mocha")).unwrap();
        let rows = vec![
            UsageRow::Text("Provider: A · connected · fresh · local · now".into()),
            UsageRow::Metric {
                label: "  Week:".into(),
                ratio: 1.0,
                value: "100.0%".into(),
            },
            UsageRow::Text("Provider: B · connected · fresh · local · now".into()),
            UsageRow::Metric {
                label: "  Week:".into(),
                ratio: 1.0,
                value: "100.0%".into(),
            },
        ];
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                draw_usage(f, area, &rows, 0, false);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let y = hardware_rows(80) as u16 + 1;
        assert_eq!(buf[(0, y)].bg, crate::tui_style::surface().bg.unwrap());
        assert_ne!(buf[(39, y)].bg, buf[(0, y)].bg);
        assert_eq!(buf[(41, y)].bg, buf[(0, y)].bg);
        let bar = (2..14)
            .map(|x| buf[(x, y + 3)].symbol())
            .collect::<String>();
        assert_eq!(bar, "⣿".repeat(12));
        assert_ne!(buf[(0, y)].symbol(), "╭");
    }
    #[test]
    fn reflows_fixed_width_cards_and_scrolls_without_inventing_metrics() {
        let rows = vec![
            UsageRow::Text("Machine: example · reachable".into()),
            UsageRow::Text("CPU —".into()),
            UsageRow::Text("GPU —".into()),
            UsageRow::Text("RAM —".into()),
            UsageRow::Text("Disk —".into()),
            UsageRow::Text("Provider: A · connected · ok · local · now".into()),
            UsageRow::Metric {
                label: "  Week:".into(),
                ratio: 0.5,
                value: "50%".into(),
            },
            UsageRow::Text("Provider: B · connected · ok · local · now".into()),
            UsageRow::Text("  Month: —".into()),
        ];
        assert!(usage_height(&rows, 30, false) > usage_height(&rows, 80, false));
        for (width, height) in [(1, 1), (80, 24), (120, 40), (158, 48)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| {
                    let area = f.area();
                    draw_usage(f, area, &rows, 0, false);
                })
                .unwrap();
            let first = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(!first.contains("0.0%"));
            let end = usage_height(&rows, width, false).saturating_sub(height as usize) as u16;
            terminal
                .draw(|f| {
                    let area = f.area();
                    draw_usage(f, area, &rows, end, false);
                })
                .unwrap();
        }
    }
    #[test]
    fn providers_use_at_most_two_columns_and_keep_bars_with_values() {
        let mut rows = Vec::new();
        for name in ["Codex", "Claude Code", "DSH", "agy"] {
            rows.push(UsageRow::Text(format!(
                "Provider: {name} · connected · fresh"
            )));
            rows.push(UsageRow::Metric {
                label: "Weekly:".into(),
                ratio: 0.5,
                value: "50.0%".into(),
            });
        }
        for width in [80, 120, 158] {
            assert_eq!(provider_columns(width), 2);
            let mut terminal = Terminal::new(TestBackend::new(width, 40)).unwrap();
            terminal
                .draw(|f| {
                    draw_usage(f, f.area(), &rows, 0, false);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let lines = (0..40)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>();
            let a = lines.iter().position(|l| l.contains("Codex")).unwrap();
            assert!(lines[a].contains("Claude Code"));
            assert!(!lines[a].contains("DSH"));
            let b = lines
                .iter()
                .position(|l| l.contains("Antigravity"))
                .unwrap();
            assert!(b > a && lines[b].contains("DSH"));
            let quota = lines
                .iter()
                .filter(|l| l.contains("50.0% used"))
                .collect::<Vec<_>>();
            assert_eq!(quota.len(), 2);
            for line in quota {
                assert_eq!(line.matches("50.0% used").count(), 2);
                assert!(line.matches('⣿').count() >= 2);
            }
        }
        assert_eq!(provider_columns(50), 1);
        let mut terminal = Terminal::new(TestBackend::new(25, 60)).unwrap();
        terminal
            .draw(|f| {
                draw_usage(f, f.area(), &rows, 0, false);
            })
            .unwrap();
        let lines = (0..60)
            .map(|y| {
                (0..25)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert_eq!(lines.iter().filter(|l| l.contains("50.0% used")).count(), 4);
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("Codex") || !l.contains("Claude"))
        );
    }

    #[test]
    fn dashboard_condenses_status_but_details_retain_observations() {
        let rows = vec![
            UsageRow::Text("Machine: private-id · reachable".into()),
            UsageRow::Text("Observation: stale · server_mirror · 2026-01-01".into()),
            UsageRow::Text("Transport: stale".into()),
            UsageRow::Text("Hardware: fresh · node · sampled now".into()),
            UsageRow::Text("CPU —".into()),
            UsageRow::Text("Provider: Codex · connected · fresh · local · now".into()),
        ];
        for details in [false, true] {
            let height = usage_height(&rows, 80, details);
            let mut terminal = Terminal::new(TestBackend::new(80, height as u16)).unwrap();
            let mut returned = 0;
            terminal
                .draw(|f| returned = draw_usage(f, f.area(), &rows, 0, details))
                .unwrap();
            assert_eq!(returned, height);
            let lines = (0..height as u16)
                .map(|y| {
                    (0..80)
                        .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>();
            assert_eq!(lines[0].trim(), "Stale");
            assert!(lines.iter().any(|l| l.contains("CPU")));
            assert!(lines.iter().any(|l| l.contains("Codex")));
            let screen = lines.join("\n");
            for fact in ["private-id", "server_mirror", "Transport:", "Hardware:"] {
                assert_eq!(screen.contains(fact), details, "{fact}");
            }
        }
        let fresh = vec![
            UsageRow::Text("Machine: id · reachable".into()),
            UsageRow::Text("Observation: fresh · node · now".into()),
        ];
        assert_eq!(summary_status(&groups(&fresh)), None);
        let absent = vec![UsageRow::Text("Machine: id · unreachable".into())];
        assert_eq!(summary_status(&groups(&absent)), Some("Unavailable"));
    }

    #[test]
    fn hardware_is_compact_and_providers_fill_available_width() {
        let rows=vec![UsageRow::Metric{label:"CPU".into(),ratio:0.5,value:"50.0% · window 200 ms".into()},UsageRow::Text("GPU —".into()),UsageRow::Metric{label:"RAM".into(),ratio:1.0,value:"100.0%".into()},UsageRow::Text("Disk —".into()),UsageRow::Text("Provider: Codex · connected · fresh".into()),UsageRow::Metric{label:"Week:".into(),ratio:0.5,value:"50.0%".into()},UsageRow::Text("Provider: Claude · connected · fresh".into()),UsageRow::Metric{label:"Week:".into(),ratio:1.0,value:"100.0%".into()}];
        for width in [80,120,158] {
            let mut t=Terminal::new(TestBackend::new(width,30)).unwrap();t.draw(|f|{draw_usage(f,f.area(),&rows,0,false);}).unwrap();let b=t.backend().buffer();
            let line=|y| (0..width).map(|x|b[(x,y)].symbol()).collect::<String>();
            assert!(line(1).contains("CPU") && line(1).contains("GPU") && line(1).contains("RAM") && line(1).contains("Disk"));
            assert!(line(1).contains("⣿") && line(2).contains("⣿"), "hardware bar occupies the same two rows as label and value");
            assert!(line(2).contains("50.0%"), "value appears on the second row");
            let y=1+hardware_rows(width) as u16;let center=(width-PROVIDER_GAP)/2;
            assert_eq!(b[(center-1,y)].bg,crate::tui_style::surface().bg.unwrap());assert_eq!(b[(width-1,y)].bg,crate::tui_style::surface().bg.unwrap());
            assert_ne!(b[(center,y)].bg,b[(center-1,y)].bg);
        }
        assert_eq!(provider_card_width(40),40);assert_eq!(hardware_columns(25),1);
    }

    #[test]
    fn image_slots_follow_scroll_and_hide_offscreen_cards() {
        let rows=vec![UsageRow::Text("Provider: Codex · connected".into()),UsageRow::Text("Provider: Claude · connected".into()),UsageRow::Text("Provider: DSH · connected".into())];
        let area=ratatui::layout::Rect::new(4,3,80,7);let slots=visible_provider_logo_slots(&rows,area,0);
        assert_eq!(slots.len(),2);assert_eq!(slots[0].0,"Codex");assert!(slots.iter().all(|(_,r)|area.contains(ratatui::layout::Position::new(r.x,r.y))));
        let scrolled=visible_provider_logo_slots(&rows,area,8);assert!(!scrolled.iter().any(|(name,_)|name=="Codex"));assert!(scrolled.iter().any(|(name,_)|name=="DSH"));
    }

}
