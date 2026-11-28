//! Headless one-shot vendor adapters for ephemeral runs.

mod claude;
mod cli;
mod codex;
mod cursor;
mod fake;
mod opencode;

pub use claude::ClaudeEphemeral;
pub use cli::resolve_on_path;
pub use codex::CodexEphemeral;
pub use cursor::CursorEphemeral;
pub use fake::FakeEphemeral;
pub use opencode::OpenCodeEphemeral;
