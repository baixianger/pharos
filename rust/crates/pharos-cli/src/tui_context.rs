//! Context size from the latest provider observation, not a live tokenizer.
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ContextUsage {
    used: Option<u64>,
    window: Option<u64>,
}
impl ContextUsage {
    pub(crate) fn from_superagent(value: &Value) -> Self {
        let usage = &value["lastUsage"]["usage"];
        Self::new(
            usage["inputTokens"].as_u64(),
            value["contextWindow"]
                .as_u64()
                .or_else(|| usage["contextWindow"].as_u64()),
        )
    }
    pub(crate) fn from_turns(value: &Value) -> Self {
        let turns = value.as_array().or_else(|| value["turns"].as_array());
        turns.map(|ts| Self::from_turn_rows(ts)).unwrap_or_default()
    }
    pub(crate) fn from_turn_rows(turns: &[Value]) -> Self {
        turns.iter().rev().flat_map(|t| t["parts"].as_array().into_iter().flatten().rev()).find(|p| p["type"] == "usage")
            .map(|p| Self::new(p["usedTokens"].as_u64().or_else(|| p["inputTokens"].as_u64()), p["contextWindow"].as_u64()))
            .unwrap_or_default()
    }

    fn new(used: Option<u64>, window: Option<u64>) -> Self {
        let window = window.filter(|w| *w > 0);
        Self { used, window }
    }
    pub(crate) fn ratio(&self) -> Option<f64> {
        let (used, window) = (self.used?, self.window?);
        (used <= window).then_some(used as f64 / window as f64)
    }
    pub(crate) fn label(&self) -> String {
        match (self.used, self.window, self.ratio()) {
            (Some(used), Some(window), Some(ratio)) => format!(
                "Context {} / {} · {:.0}%",
                compact(used), compact(window),
                ratio * 100.0
            ),
            _ => "Context (last request) —".into(),
        }
    }
    pub(crate) fn render_footer(&self, frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect) {
        frame.render_widget(ratatui::widgets::Paragraph::new(self.label()).style(crate::tui_style::muted()), area);
    }
}
fn compact(n: u64) -> String {
    let (d, suffix) = if n >= 1_000_000 { (1_000_000, "m") } else if n >= 1_000 { (1_000, "k") } else { return n.to_string() };
    let tenths = n.saturating_mul(10) / d;
    if tenths % 10 == 0 { format!("{}{}", tenths / 10, suffix) } else { format!("{}.{}{}", tenths / 10, tenths % 10, suffix) }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_latest_measurement_does_not_reuse_older_context() {
        let usage = ContextUsage::from_turns(&json!([
            {"parts":[{"type":"usage","usedTokens":20,"contextWindow":100}]},
            {"parts":[{"type":"usage","inputTokens":70}]}
        ]));
        assert_eq!(usage.ratio(), None);
        assert!(usage.label().ends_with("—"));
    }
    #[test]
    fn latest_observation_not_total_and_invalid_unknown() {
        let c = ContextUsage::from_superagent(
            &json!({"lastUsage":{"usage":{"inputTokens":400,"totalTokens":900}},"contextWindow":1000}),
        );
        assert_eq!(c.ratio(), Some(0.4));
        assert_eq!(
            ContextUsage::from_superagent(
                &json!({"lastUsage":{"usage":{"inputTokens":100}},"contextWindow":0})
            )
            .ratio(),
            None
        );
        assert_eq!(ContextUsage::from_turns(&json!([{"parts":[{"type":"usage","usedTokens":20,"contextWindow":100}]},{"parts":[{"type":"usage","usedTokens":80,"contextWindow":100}]}])).ratio(),Some(0.8));
        assert_eq!(
            ContextUsage::from_turns(
                &json!([{"parts":[{"type":"usage","usedTokens":101,"contextWindow":100}]}])
            )
            .ratio(),
            None
        );
    }
    #[test]
    fn footer_compacts_actual_observations() {
        assert_eq!(ContextUsage::new(Some(1500), Some(200_000)).label(), "Context 1.5k / 200k · 1%");
        assert!(ContextUsage::new(None, Some(1000)).label().ends_with("—"));
    }

}
