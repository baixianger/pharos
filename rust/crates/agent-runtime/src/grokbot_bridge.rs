//! Grokbot replies use the shared explicit chat API; no separate queue driver.
pub fn describe_wiring() -> &'static str {
    "Grokbot: scoped chat.reply; human-proxy wake requires a supported Sessions adapter"
}
