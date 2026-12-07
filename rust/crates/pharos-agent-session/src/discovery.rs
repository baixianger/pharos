//! Provider-neutral description of a vendor's on-disk session layout.
//!
//! The core discovery pass stays shared: it walks bounded directories and runs
//! one shared, bounded JSON/JSONL metadata reader; it never has a per-vendor
//! parser or a `match(agent)` format branch. Only the vendor-owned knowledge
//! (which directories, which extensions, how deep, which environment override
//! and which files are not sessions) lives here as a small value supplied by
//! each provider crate.

use std::path::Path;

/// One vendor's discovery layout, owned and returned by its provider crate.
#[derive(Clone, Copy, Debug)]
pub struct DiscoverySourceSpec {
    /// Provider label used by the parser and the session record.
    pub agent: &'static str,
    /// Session directories relative to the user's home.
    pub rel_dirs: &'static [&'static str],
    /// File extensions the bounded scan may read.
    pub extensions: &'static [&'static str],
    /// Directory recursion limit for this vendor's layout.
    pub max_depth: usize,
    /// Environment variable that relocates the vendor home, plus the session
    /// subdirectory under it (for example `CODEX_HOME` + `sessions`).
    pub env_dir: Option<(&'static str, &'static str)>,
    /// Extra filter for layouts whose matched files are not all sessions.
    pub path_filter: Option<fn(&Path) -> bool>,
}
