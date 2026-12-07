//! OpenCode SessionAdapter implementations.
mod opencode_adapter;
mod opencode_http_adapter;
pub use opencode_adapter::{OpenCodeCliAdapter, resolve_opencode_executable};
pub use opencode_http_adapter::OpenCodeHttpAdapter;
