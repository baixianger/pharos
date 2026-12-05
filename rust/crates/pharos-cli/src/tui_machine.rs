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
fn bar(value: Option<f64>, quota: bool) -> String {
    match value.filter(|v| v.is_finite() && *v >= 0.0 && (quota || *v <= 100.0)) {
        None => "—".into(),
        Some(v) => {
            let filled = ((v.min(100.0) / 10.0).round() as usize).min(10);
            format!("[{}{}] {v:.1}%", "█".repeat(filled), "░".repeat(10 - filled))
        }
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
pub(crate) fn usage_lines(machine_name: &str, value: &Value) -> Result<Vec<String>, String> {
    let snapshot: MachineUsageSnapshot = serde_json::from_value(value.clone())
        .map_err(|_| "Invalid machine usage response".to_owned())?;
    let mut lines = vec![
        format!(
            "Machine: {} · {}",
            safe(machine_name),
            if snapshot.reachable {
                "reachable"
            } else {
                "unreachable"
            }
        ),
        format!(
            "Observation: {}",
            observation(snapshot.observation.as_ref())
        ),
    ];
    if let Some(stale) = value.get("transportStale").and_then(Value::as_bool) {
        lines.push(format!(
            "Transport: {}",
            if stale { "stale" } else { "current" }
        ));
    }
    if let Some(source) = raw_observation(value.get("sourceObservation")) {
        lines.push(format!("Source observation: {source}"));
    }
    if let Some(m) = snapshot.system_metrics.as_ref() {
        lines.push(format!(
            "Hardware: {} · sampled {}",
            observation(m.observation.as_ref()),
            optional(m.sampled_at.as_deref())
        ));
        if let Some(source) = raw_observation(
            value
                .get("systemMetrics")
                .and_then(|v| v.get("sourceObservation")),
        ) {
            lines.push(format!("Hardware source: {source}"));
        }
        lines.push(format!("CPU {} · window {}", bar(m.cpu_percent, false),
            m.cpu_sample_window_ms.filter(|ms| (1..=60_000).contains(ms))
                .map(|ms| format!("{ms} ms")).unwrap_or_else(|| "—".into())));
        lines.push(format!("GPU {}", bar(m.gpu_percent, false)));
        lines.push(format!("RAM {} · {} / {}", bar(m.memory_percent, false), bytes(m.memory_used_bytes), bytes(m.memory_total_bytes)));
        lines.push(format!("Disk {} · {} / {}", bar(m.disk_percent, false), bytes(m.disk_used_bytes), bytes(m.disk_total_bytes)));
    } else {
        lines.push("Hardware: unknown · sampled —".into());
        lines.push("CPU — · window —".into());
        lines.push("GPU —".into());
        lines.push("RAM — · — / —".into());
        lines.push("Disk — · — / —".into());
    }
    for provider in &snapshot.providers {
        lines.push(format!(
            "Provider: {} · {} · {}",
            safe(&provider.name),
            safe(&provider.status),
            observation(provider.observation.as_ref())
        ));
        for window in &provider.windows {
            let usage = if window.unlimited == Some(true) {
                "unlimited".into()
            } else {
                bar(window.used_percent, true)
            };
            let mut line = format!("  {}: {}", safe(&window.label), usage);
            if window.used_amount.is_some() || window.limit_amount.is_some() {
                line.push_str(&format!(
                    " · {} / {} {}",
                    number(window.used_amount),
                    number(window.limit_amount),
                    optional(window.unit.as_deref())
                ));
            }
            if let Some(reset) = window.resets_at.as_deref() {
                line.push_str(&format!(" · resets {}", safe(reset)));
            }
            lines.push(line);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn snapshot() -> Value {
        json!({"machineId":"local","displayName":"Node","reachable":true,"updatedAt":"2026-01-01T00:00:00Z","providers":[]})
    }
    #[test]
    fn absent_metrics_are_not_zero() {
        let lines = usage_lines("Laptop", &snapshot()).unwrap().join("\n");
        assert!(lines.contains("CPU — · window —"));
        assert!(lines.contains("GPU —"));
        assert!(!lines.contains("0.0%"));
    }
    #[test]
    fn keeps_stale_transport_and_original_source() {
        let mut v = snapshot();
        v["transportStale"] = json!(true);
        v["sourceObservation"] =
            json!({"status":"partial","source":"node","sampledAt":"2026-01-01"});
        v["observation"] = json!({"status":"stale","source":"server_mirror"});
        let lines = usage_lines("Laptop", &v).unwrap().join("\n");
        assert!(lines.contains("Transport: stale"));
        assert!(lines.contains("partial · node · 2026-01-01"));
    }
    #[test]
    fn validates_percentages_without_fabrication() {
        let mut v = snapshot();
        v["systemMetrics"] =
            json!({"cpuPercent":101.0,"gpuPercent":0.0,"memoryPercent":-1.0,"diskPercent":100.0});
        let lines = usage_lines("Laptop", &v).unwrap().join("\n");
        assert!(lines.contains("CPU — · window —"));
        assert!(lines.contains("GPU [░░░░░░░░░░] 0.0%"));
        assert!(lines.contains("Disk [██████████] 100.0%"));
    }
    #[test]
    fn quota_overage_and_cpu_window_remain_visible() {
        let mut v = snapshot();
        v["systemMetrics"] = json!({"cpuPercent":42.0,"cpuSampleWindowMs":1200});
        v["providers"] = json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"Month","usedPercent":125.0}]}]);
        let lines = usage_lines("Laptop", &v).unwrap().join("\n");
        assert!(lines.contains("42.0% · window 1200 ms"));
        assert!(lines.contains("Month: [██████████] 125.0%"));
    }
    #[test]
    fn unknown_invalid_and_unlimited_do_not_draw_false_bars() {
        assert_eq!(bar(Some(f64::NAN), true), "—");
        assert_eq!(bar(Some(f64::INFINITY), false), "—");
        assert_eq!(bar(Some(-1.0), true), "—");
        assert_eq!(bar(Some(101.0), false), "—");
        let mut v = snapshot();
        v["providers"] = json!([{"id":"p","name":"Provider","installed":true,"status":"connected","windows":[{"label":"No limit","unlimited":true,"usedPercent":0.0}]}]);
        let lines = usage_lines("Laptop", &v).unwrap().join("\n");
        assert!(lines.contains("No limit: unlimited"));
        assert!(!lines.contains("No limit: ["));
    }
    #[test]
    fn provider_text_cannot_inject_terminal_controls() {
        let mut v = snapshot();
        v["providers"] = json!([{"id":"p","name":"Bad\u{001b}[31m\nInjected","installed":true,"status":"stale","windows":[{"label":"week\rnext","usedPercent":5.0}]}]);
        let lines = usage_lines("a\u{1b}[2J", &v).unwrap();
        assert!(lines.iter().all(|l| !l.chars().any(char::is_control)));
        assert!(lines.iter().any(|l| l.contains("week next")));
    }
}
