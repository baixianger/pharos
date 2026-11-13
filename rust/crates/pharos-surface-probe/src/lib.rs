//! Host-derived probes for the union right-panel session surface (REPORT §8).
//!
//! This crate owns the **host-side** half of surface ingestion: things that are true
//! of the machine/checkout rather than of a vendor session. It is intentionally
//! outside `pharos-protocol` (no IO) and outside the adapter crates (no vendor
//! frames): the dsh/codex adapters and `pharos-session` can share it.
//!
//! What it provides:
//! - [`git::parse_git_status_v2`] / [`git::git_section`]: derived git branch/status.
//! - [`tree::project_tree_section`] / [`tree::list_dir_entries`]: cwd/roots + entries.
//! - [`fs_probe::read_file_limited`] / [`fs_probe::hash_file_sha256`]: bounded bytes
//!   and content digests for artifact/image ingestion.
//! - [`sha256::sha256_hex`]: the dependency-free digest also used for deterministic
//!   adapter artifact ids.
//!
//! Honesty rules:
//! - a probe only returns `Some` when it actually observed the state;
//! - probe-derived git output always carries `derivedFrom`, so the UI can badge it;
//! - byte reads are bounded and report `truncated` instead of silently shortening.

pub mod fs_probe;
pub mod git;
pub mod sha256;
pub mod tree;

pub use fs_probe::{ProbeFile, hash_file_sha256, read_file_limited};
pub use git::{git_available, git_section, parse_git_status_v2};
pub use sha256::{Sha256, sha256, sha256_hex};
pub use tree::{ProbeDirEntry, list_dir_entries, project_tree_section};
