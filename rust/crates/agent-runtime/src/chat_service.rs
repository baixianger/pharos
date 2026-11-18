//! The shared HTTP service owns collaboration; Runtime is a native Session client.
pub fn describe_wiring() -> &'static str {
    "explicit chat.reply -> owning pharos-http service; no local chat writer or final-answer relay"
}
