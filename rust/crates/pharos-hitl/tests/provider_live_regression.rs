//! Opt-in provider live-regression suite (t256u part 2) — version probe,
//! drift detection and the evidence back-channel.
//!
//! **Never part of the default gates.** Without `PHAROS_LIVE_REGRESSION=1` both
//! tests print a skip line and return; the normal `cargo test --workspace` run
//! stays hermetic and fast.
//!
//! The end-to-end dialog induction itself is driven by
//! `scripts/provider-live-regression.sh`, which starts `pharos serve` with one
//! live adapter per provider, induces each supported dialog type through the
//! real API, answers it, and verifies the provider channel accepted the answer.
//! For Codex it reuses the existing `codex_hitl_live` round-trip
//! (`PHAROS_RUST_SESSION_HITL_LIVE=1`) instead of forking a conflicting gate.
//! This test provides the two pieces the script needs and cannot do honestly in
//! shell:
//!
//! 1. locate each installed vendor CLI, record `--version`, and **fail loudly on
//!    a CLI version change** against the recorded evidence;
//! 2. after a successful live run, write the live cells into
//!    `docs/providers/live-evidence.json` — the same sidecar the generated
//!    `CAPABILITIES.md` reads — so the table is updated through the bless path,
//!    never by hand.
//!
//! Gates:
//!
//! - `PHAROS_LIVE_REGRESSION=1` — required for any work at all.
//! - `PHAROS_LIVE_ALLOW_VERSION_BUMP=1` — accept a detected CLI bump for this run
//!   (it is still reported prominently and the sidecar is not rewritten).
//! - `PHAROS_LIVE_UPDATE=1` plus `PHAROS_LIVE_PROVIDER`,
//!   `PHAROS_LIVE_DATE`, `PHAROS_LIVE_CLI_VERSION`, `PHAROS_LIVE_EVIDENCE`,
//!   `PHAROS_LIVE_KINDS` (comma-separated) — record the live evidence; the shell
//!   script then re-blesses the generated doc.

use std::env;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

#[path = "support/live_evidence.rs"]
mod live_evidence;

use live_evidence::{load_sidecar, record_live_verification};

/// The adapter/CLI targets this suite probes. `capabilities_key` is the key in
/// `docs/providers/live-evidence.json`; `bins` are tried in order (absolute
/// Homebrew paths first on the Mac mini, then PATH).
struct Target {
    capabilities_key: &'static str,
    display: &'static str,
    bins: &'static [&'static str],
    version_args: &'static [&'static str],
    dialog_test: &'static str,
}

const TARGETS: &[Target] = &[
    Target {
        capabilities_key: "codex",
        display: "Codex app-server",
        bins: &["/opt/homebrew/bin/codex", "codex"],
        version_args: &["--version"],
        dialog_test: "codex_hitl_live.rs with PHAROS_RUST_SESSION_HITL_LIVE=1 \
                     (real item/*/requestApproval round-trip)",
    },
    Target {
        capabilities_key: "dsh",
        display: "DeepSeek Harness (dsh)",
        bins: &["/opt/homebrew/bin/dsh", "dsh"],
        version_args: &["--version"],
        dialog_test: "pharos serve --session-adapter dsh through the live script \
                     (user-questions/request + approval/request on the real $events/result channel)",
    },
    Target {
        capabilities_key: "cursor-acp",
        display: "Cursor ACP",
        bins: &[
            "cursor-agent",
            "agent",
            "/Users/pai/.local/bin/cursor-agent",
        ],
        version_args: &["--version"],
        dialog_test: "pharos serve --session-adapter cursor-acp through the live script \
                     (cursor/ask_question + session/request_permission via agent acp)",
    },
    Target {
        capabilities_key: "claude",
        display: "Claude Code",
        bins: &["claude", "/opt/homebrew/bin/claude"],
        version_args: &["--version"],
        dialog_test: "pharos serve --session-adapter claude through the live script \
                     (control_request AskUserQuestion via PHAROS_CLAUDE_BIN)",
    },
    Target {
        capabilities_key: "agy",
        display: "Antigravity (agy)",
        bins: &["agy", "/opt/homebrew/bin/agy"],
        version_args: &["--version"],
        dialog_test: "pharos serve --session-adapter agy through the live script \
                     (session/request_permission only; question elicitation stays gated)",
    },
];

fn gated() -> bool {
    env::var("PHAROS_LIVE_REGRESSION").ok().as_deref() == Some("1")
}

struct Installed {
    target: &'static Target,
    binary: String,
    version: String,
    raw_version: String,
}

/// Pull a version token (`0.167.0`, `2026.11.10-731fb78`, `1.5.3`) out of a
/// vendor `--version` line. Vendors prefix the version inconsistently, so the
/// first digit-leading token wins; the raw line is kept for the evidence log.
fn extract_version(raw: &str) -> String {
    for token in raw.split_whitespace() {
        let token = token.trim_matches(|c: char| c == ',' || c == ';' || c == ')' || c == '(');
        let candidate = token
            .strip_prefix('v')
            .or_else(|| token.strip_prefix('V'))
            .unwrap_or(token);
        if candidate.chars().next().is_some_and(|c| c.is_ascii_digit())
            && candidate.contains('.')
            && candidate
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return candidate.to_owned();
        }
    }
    raw.trim().to_owned()
}

fn probe(target: &'static Target) -> Option<Installed> {
    for binary in target.bins {
        let output = match Command::new(binary).args(target.version_args).output() {
            Ok(output) => output,
            Err(_) => continue,
        };
        if !output.status.success() {
            continue;
        }
        let mut raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if raw.is_empty() {
            raw = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        }
        if raw.is_empty() {
            continue;
        }
        let version = extract_version(raw.lines().next().unwrap_or_default());
        return Some(Installed {
            target,
            binary: (*binary).to_owned(),
            version,
            raw_version: raw,
        });
    }
    None
}

fn installed_targets() -> Vec<Installed> {
    TARGETS.iter().filter_map(probe).collect()
}

fn recorded_version<'a>(sidecar: &'a Value, key: &'a str) -> Option<&'a str> {
    live_evidence::live_cli_version(sidecar, key)
        .or_else(|| live_evidence::known_cli_version(sidecar, key))
}

#[test]
fn live_regression_version_probe_and_drift() {
    if !gated() {
        eprintln!(
            "skip: set PHAROS_LIVE_REGRESSION=1 to probe installed provider CLIs and detect \
             version drift (opt-in; never part of the default gates)"
        );
        return;
    }

    let sidecar = load_sidecar();
    let installed = installed_targets();
    let allow_bump = env::var("PHAROS_LIVE_ALLOW_VERSION_BUMP").ok().as_deref() == Some("1");

    eprintln!("== provider live regression: CLI versions ==");
    for target in TARGETS {
        match installed
            .iter()
            .find(|installed| installed.target.capabilities_key == target.capabilities_key)
        {
            Some(installed) => eprintln!(
                "{:<12} ({}) installed  {}  ({}), raw: {}",
                target.capabilities_key,
                target.display,
                installed.version,
                installed.binary,
                installed.raw_version
            ),
            None => eprintln!(
                "{:<12} ({}) not installed — skipped; dialog check would be: {}",
                target.capabilities_key, target.display, target.dialog_test
            ),
        }
    }
    if installed.is_empty() {
        eprintln!(
            "warning: no provider CLI found on PATH; install/point at a vendor CLI before \
             running the live regression, or set PHAROS_LIVE_PROVIDER in the shell script"
        );
        return;
    }

    let mut drifts = Vec::new();
    for installed in &installed {
        let key = installed.target.capabilities_key;
        let Some(recorded) = recorded_version(&sidecar, key) else {
            eprintln!(
                "{key:<12} no recorded CLI version (new provider) — live cells will record {}",
                installed.version
            );
            continue;
        };
        if recorded == installed.version {
            eprintln!(
                "{key:<12} version matches recorded evidence: {}",
                installed.version
            );
            continue;
        }
        drifts.push(format!(
            "{key}: recorded {recorded} -> installed {} ({})",
            installed.version, installed.binary
        ));
        eprintln!(
            "!! {key:<12} CLI VERSION BUMP: recorded {recorded}, installed {}",
            installed.version
        );
    }

    if drifts.is_empty() {
        return;
    }

    let summary = format!(
        "provider CLI version change detected:\n  {}\n\n\
         Do NOT silently overwrite the live cells. Capture/refresh the golden fixtures for the \
         new version, re-run the live suite end-to-end, then update docs/providers/live-evidence.json \
         and re-bless CAPABILITIES.md (PHAROS_BLESS_CAPABILITIES=1). To accept a known bump for this \
         run only, set PHAROS_LIVE_ALLOW_VERSION_BUMP=1.",
        drifts.join("\n  ")
    );
    if allow_bump {
        eprintln!(
            "warning: PHAROS_LIVE_ALLOW_VERSION_BUMP=1 — accepting the version bump for this run \
             WITHOUT recording it:\n{summary}"
        );
        return;
    }
    panic!("{summary}");
}

#[test]
fn live_regression_records_evidence_via_bless_path() {
    if !gated() || env::var("PHAROS_LIVE_UPDATE").ok().as_deref() != Some("1") {
        eprintln!(
            "skip: set PHAROS_LIVE_REGRESSION=1 and PHAROS_LIVE_UPDATE=1 (with \
             PHAROS_LIVE_PROVIDER/DATE/CLI_VERSION/EVIDENCE/KINDS) to record live evidence"
        );
        return;
    }

    let key = env::var("PHAROS_LIVE_PROVIDER").expect("PHAROS_LIVE_PROVIDER is required");
    let date = env::var("PHAROS_LIVE_DATE").unwrap_or_else(|_| live_evidence::utc_date());
    let cli_version =
        env::var("PHAROS_LIVE_CLI_VERSION").expect("PHAROS_LIVE_CLI_VERSION is required");
    let evidence = env::var("PHAROS_LIVE_EVIDENCE").expect("PHAROS_LIVE_EVIDENCE is required");
    let kinds: Vec<String> = env::var("PHAROS_LIVE_KINDS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .map(str::to_owned)
        .collect();
    assert!(
        !kinds.is_empty(),
        "PHAROS_LIVE_KINDS must list the dialog kinds actually verified (e.g. approval-request,question-single)"
    );
    let evidence_path = Path::new(&evidence);
    assert!(
        evidence_path.exists(),
        "PHAROS_LIVE_EVIDENCE must point at a real evidence file/dir, got {}",
        evidence_path.display()
    );

    let mut sidecar = load_sidecar();
    record_live_verification(&mut sidecar, &key, &date, &cli_version, &evidence, &kinds);
    eprintln!(
        "recorded live evidence for {key}: {date} {cli_version} kinds={} evidence={}",
        kinds.join(","),
        evidence
    );
    eprintln!(
        "next: PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc \
         (the shell script does this automatically)"
    );
}

#[test]
fn version_extraction_handles_vendor_lines() {
    // Purely local: documents the vendor `--version` formats the suite expects.
    assert_eq!(extract_version("codex-cli 0.167.0"), "0.167.0");
    assert_eq!(extract_version("dsh 0.2.2-rc.1"), "0.2.2-rc.1");
    assert_eq!(extract_version("1.5.3"), "1.5.3");
    assert_eq!(
        extract_version("cursor-agent 2026.11.10-731fb78"),
        "2026.11.10-731fb78"
    );
    assert_eq!(extract_version("v1.2.3 (build 7)"), "1.2.3");
}
