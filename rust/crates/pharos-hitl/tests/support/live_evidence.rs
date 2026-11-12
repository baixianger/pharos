//! Shared, read-only helpers for the generated capability doc and the opt-in
//! live regression suite.
//!
//! Both integration tests need the same repo-relative paths and the same
//! `docs/providers/live-evidence.json` accessors. Keeping them here (a
//! `tests/support` module) avoids a third hand-maintained copy of the sidecar
//! schema. This file is compiled into each test crate that includes it via
//! `#[path = "support/live_evidence.rs"] mod live_evidence;`.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// Repo root, derived from this crate's manifest dir
/// (`<repo>/rust/crates/pharos-hitl`).
pub fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .join("../../..")
        .canonicalize()
        .unwrap_or_else(|_| manifest.join("../../.."))
}

pub fn sidecar_path() -> PathBuf {
    repo_root().join("docs/providers/live-evidence.json")
}

pub fn capabilities_doc_path() -> PathBuf {
    repo_root().join("docs/providers/CAPABILITIES.md")
}

pub fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers")
}

/// Load and say a little about what went wrong if the sidecar is malformed.
pub fn load_sidecar() -> Value {
    let path = sidecar_path();
    let raw = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "cannot read live-evidence sidecar {}: {error}; \
             it is committed at docs/providers/live-evidence.json",
            path.display()
        )
    });
    let value: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", path.display()));
    assert_eq!(
        value["schemaVersion"],
        1,
        "{}: unsupported schemaVersion (expected 1)",
        path.display()
    );
    value
}

pub fn provider<'a>(sidecar: &'a Value, key: &str) -> &'a Value {
    sidecar
        .get("providers")
        .and_then(|providers| providers.get(key))
        .unwrap_or_else(|| panic!("live-evidence sidecar has no providers.{key} entry"))
}

pub fn known_cli_version<'a>(sidecar: &'a Value, key: &str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("knownCliVersion")
        .and_then(Value::as_str)
}

pub fn capture_date<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("captureDate")
        .and_then(Value::as_str)
}

pub fn capture_evidence<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("captureEvidence")
        .and_then(Value::as_str)
}

pub fn live_verified(sidecar: &Value, key: &str) -> bool {
    provider(sidecar, key)
        .get("liveVerified")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn live_date<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("liveDate")
        .and_then(Value::as_str)
}

pub fn live_cli_version<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("liveCliVersion")
        .and_then(Value::as_str)
}

pub fn live_evidence<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    provider(sidecar, key)
        .get("liveEvidence")
        .and_then(Value::as_str)
}

pub fn live_kinds(sidecar: &Value, key: &str) -> Vec<String> {
    provider(sidecar, key)
        .get("liveKinds")
        .and_then(Value::as_array)
        .map(|kinds| {
            kinds
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Record a successful end-to-end verification for one provider and write the
/// sidecar back atomically. Only the live suite calls this; the generated doc
/// is re-blessed afterwards so the table changes through the bless path.
pub fn record_live_verification(
    sidecar: &mut Value,
    key: &str,
    date: &str,
    cli_version: &str,
    evidence: &str,
    kinds: &[String],
) {
    let entry = sidecar
        .get_mut("providers")
        .and_then(|providers| providers.get_mut(key))
        .unwrap_or_else(|| panic!("live-evidence sidecar has no providers.{key} entry"));
    entry["liveVerified"] = Value::Bool(true);
    entry["liveDate"] = Value::String(date.to_owned());
    entry["liveCliVersion"] = Value::String(cli_version.to_owned());
    entry["liveEvidence"] = Value::String(evidence.to_owned());
    entry["liveKinds"] = Value::Array(
        kinds
            .iter()
            .map(|kind| Value::String(kind.clone()))
            .collect(),
    );
    write_sidecar(sidecar);
}

pub fn write_sidecar(sidecar: &Value) {
    let path = sidecar_path();
    let mut rendered =
        serde_json::to_string_pretty(sidecar).expect("serialize live-evidence sidecar");
    rendered.push('\n');
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", parent.display()));
    }
    fs::write(&path, rendered)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
}

/// `YYYY-MM-DD` in UTC. The live suite requires the operator to pass the
/// Copenhagen date explicitly (`PHAROS_LIVE_DATE`) so the recorded evidence is
/// unambiguous; this helper is only a fallback for local reporting.
pub fn utc_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
