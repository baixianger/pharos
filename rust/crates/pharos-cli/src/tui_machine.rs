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
pub(crate) enum UsageRow { Text(String), Metric { label: String, ratio: f64, value: String } }
fn metric(label: String, value: Option<f64>, quota: bool, detail: String) -> UsageRow {
    match value.filter(|v| v.is_finite() && *v >= 0.0 && (quota || *v <= 100.0)) {
        Some(value) => UsageRow::Metric { label, ratio: (value / 100.0).min(1.0), value: format!("{value:.1}%{detail}") },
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
    let snapshot: MachineUsageSnapshot = serde_json::from_value(value.clone()).map_err(|_| "Invalid machine usage response".to_owned())?;
    let mut rows = vec![UsageRow::Text(format!("Machine: {} · {}", safe(machine_name), if snapshot.reachable { "reachable" } else { "unreachable" })), UsageRow::Text(format!("Observation: {}", observation(snapshot.observation.as_ref())))];
    if let Some(stale) = value.get("transportStale").and_then(Value::as_bool) { rows.push(UsageRow::Text(format!("Transport: {}", if stale { "stale" } else { "current" }))); }
    if let Some(source) = raw_observation(value.get("sourceObservation")) { rows.push(UsageRow::Text(format!("Source observation: {source}"))); }
    if let Some(m) = snapshot.system_metrics.as_ref() {
        rows.push(UsageRow::Text(format!("Hardware: {} · sampled {}", observation(m.observation.as_ref()), optional(m.sampled_at.as_deref()))));
        if let Some(source) = raw_observation(value.get("systemMetrics").and_then(|v| v.get("sourceObservation"))) { rows.push(UsageRow::Text(format!("Hardware source: {source}"))); }
        let window = m.cpu_sample_window_ms.filter(|ms| (1..=60_000).contains(ms)).map(|ms| format!("{ms} ms")).unwrap_or_else(|| "—".into());
        rows.push(metric("CPU".into(), m.cpu_percent, false, format!(" · window {window}")));
        rows.push(metric("GPU".into(), m.gpu_percent, false, String::new()));
        rows.push(metric("RAM".into(), m.memory_percent, false, format!(" · {} / {}", bytes(m.memory_used_bytes), bytes(m.memory_total_bytes))));
        rows.push(metric("Disk".into(), m.disk_percent, false, format!(" · {} / {}", bytes(m.disk_used_bytes), bytes(m.disk_total_bytes))));
    } else {
        for line in ["Hardware: unknown · sampled —", "CPU — · window —", "GPU —", "RAM — · — / —", "Disk — · — / —"] { rows.push(UsageRow::Text(line.into())); }
    }
    for provider in &snapshot.providers {
        rows.push(UsageRow::Text(format!("Provider: {} · {} · {}", safe(&provider.name), safe(&provider.status), observation(provider.observation.as_ref()))));
        for window in &provider.windows {
            let mut detail = String::new();
            if window.used_amount.is_some() || window.limit_amount.is_some() { detail.push_str(&format!(" · {} / {} {}", number(window.used_amount), number(window.limit_amount), optional(window.unit.as_deref()))); }
            if let Some(reset) = window.resets_at.as_deref() { detail.push_str(&format!(" · resets {}", safe(reset))); }
            let label = format!("  {}:", safe(&window.label));
            rows.push(if window.unlimited == Some(true) { UsageRow::Text(format!("{label} unlimited{detail}")) } else { metric(label, window.used_percent, true, detail) });
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn snapshot() -> Value { json!({"machineId":"local","displayName":"Node","reachable":true,"updatedAt":"2026-01-01T00:00:00Z","providers":[]}) }
    fn text(rows: &[UsageRow]) -> String { rows.iter().filter_map(|r| match r { UsageRow::Text(t) => Some(t.as_str()), _ => None }).collect::<Vec<_>>().join("\n") }
    #[test] fn absent_metrics_are_not_zero() { let rows = usage_rows("Laptop", &snapshot()).unwrap(); let t = text(&rows); assert!(t.contains("CPU — · window —") && t.contains("GPU —")); assert!(!t.contains("0.0%")); }
    #[test] fn keeps_stale_transport_and_original_source() { let mut v=snapshot(); v["transportStale"]=json!(true); v["sourceObservation"]=json!({"status":"partial","source":"node","sampledAt":"2026-01-01"}); v["observation"]=json!({"status":"stale","source":"server_mirror"}); let t=text(&usage_rows("Laptop",&v).unwrap()); assert!(t.contains("Transport: stale") && t.contains("partial · node · 2026-01-01") && t.contains("stale · server_mirror")); }
    #[test] fn validates_percentages_without_fabrication() { let mut v=snapshot(); v["systemMetrics"]=json!({"cpuPercent":101.0,"gpuPercent":0.0,"memoryPercent":-1.0,"diskPercent":100.0}); let rows=usage_rows("Laptop",&v).unwrap(); assert!(text(&rows).contains("CPU — · window —")); assert!(rows.iter().any(|r| matches!(r, UsageRow::Metric{label,ratio,..} if label=="GPU" && *ratio==0.0))); assert!(rows.iter().any(|r| matches!(r, UsageRow::Metric{label,ratio,..} if label=="Disk" && *ratio==1.0))); }
    #[test] fn quota_overage_and_cpu_window_remain_visible() { let mut v=snapshot(); v["systemMetrics"]=json!({"cpuPercent":42.0,"cpuSampleWindowMs":1200}); v["providers"]=json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"Month","usedPercent":125.0}]}]); let rows=usage_rows("Laptop",&v).unwrap(); assert!(rows.iter().any(|r| matches!(r,UsageRow::Metric{label,value,..} if label=="CPU" && value.contains("42.0% · window 1200 ms")))); assert!(rows.iter().any(|r| matches!(r,UsageRow::Metric{label,ratio,value} if label.contains("Month") && *ratio==1.0 && value.contains("125.0%")))); }
    #[test] fn unknown_invalid_and_unlimited_do_not_draw_false_bars() { for v in [f64::NAN,f64::INFINITY,-1.0] { assert!(matches!(metric("x".into(),Some(v),true,String::new()),UsageRow::Text(_))); } assert!(matches!(metric("x".into(),Some(101.0),false,String::new()),UsageRow::Text(_))); let mut v=snapshot(); v["providers"]=json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"Unlimited","unlimited":true,"usedPercent":0.0}]}]); let rows=usage_rows("Laptop",&v).unwrap(); assert!(text(&rows).contains("Unlimited: unlimited")); assert!(!rows.iter().any(|r| matches!(r,UsageRow::Metric{label,..} if label.contains("Unlimited")))); }
    #[test] fn provider_text_cannot_inject_terminal_controls() { let mut v=snapshot(); v["providers"]=json!([{"id":"p","name":"Bad\u{001b}[31m\nInjected\u{202e}","installed":true,"status":"stale","windows":[{"label":"week\rnext","usedPercent":5.0}]}]); let rows=usage_rows("a\u{1b}[2J",&v).unwrap(); for row in rows { let parts: Vec<&str> = match &row { UsageRow::Text(t)=>vec![t],UsageRow::Metric{label,value,..}=>vec![label,value] }; assert!(parts.iter().all(|s| !s.chars().any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))); } }
}
