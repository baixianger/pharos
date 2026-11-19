//! Generated full-dimension Provider support audit doc & regression-matrix
//! drift / mutation proof gates.
//!
//! Source of truth: `docs/providers/regression-matrix.json`, cross-checked
//! against `pharos_api::hitl_capabilities_for`, `docs/providers/live-evidence.json`,
//! and real source/evidence paths in this repository.
//!
//! Renders `docs/providers/SUPPORT-AUDIT.md`. Runs in the normal
//! `cargo test --workspace` gates and fails if:
//! - the committed markdown doc drifts from `regression-matrix.json`,
//! - any declared source path or `repo_file` evidence path does not exist,
//! - any cell is blank or promotes simulated/blocked evidence to `live_verified`,
//! - any protocol-upgrade mutation fails to be detected by the mappers.
//!
//! Intentional updates:
//!
//! ```text
//! PHAROS_BLESS_PROVIDER_MATRIX=1 cargo test -p pharos-hitl --test provider_matrix_doc
//! ```

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

use pharos_api::{QuestionAnswerDisposition, hitl_capabilities_for};
use pharos_hitl::{QuestionProvider, map_outbound, map_question_inbound};
use serde_json::{Value, json};

#[path = "support/live_evidence.rs"]
mod live_evidence;

use live_evidence::{fixtures_root, load_sidecar, repo_root};

const REQUIRED_CAPABILITIES: &[&str] = &[
    "session",
    "hitl",
    "queue_steer_recovery",
    "channel_thread",
    "context_summary",
    "machines_inventory_quota",
];

const ALLOWED_OFFLINE_STATUSES: &[&str] =
    &["passed", "not_applicable", "rejected_by_design", "missing"];

const ALLOWED_LIVE_STATUSES: &[&str] = &[
    "live_verified",
    "live_verified_older_version",
    "simulated_only",
    "not_applicable",
    "rejected_by_design",
    "blocked",
    "unverified",
];

fn matrix_path() -> PathBuf {
    repo_root().join("docs/providers/regression-matrix.json")
}

fn audit_doc_path() -> PathBuf {
    repo_root().join("docs/providers/SUPPORT-AUDIT.md")
}

fn load_matrix() -> Value {
    let path = matrix_path();
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
    let value: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("{} is not valid JSON: {err}", path.display()));
    assert_eq!(
        value["schemaVersion"],
        1,
        "{}: unsupported schemaVersion",
        path.display()
    );
    value
}

fn validate_evidence_path(root: &Path, reach: &str, path: &str) -> Result<(), String> {
    if reach == "external_unreachable" {
        return if path.is_empty() {
            Err("historical path must not be empty".into())
        } else {
            Ok(())
        };
    }
    let relative = Path::new(path);
    if path.is_empty()
        || !relative
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
    {
        return Err(format!(
            "evidence must be a repository-relative path: {path}"
        ));
    }
    match reach {
        "repo_file" if relative.starts_with("internal") => Err(format!(
            "ignored internal evidence must be local_artifact, not repo_file: {path}"
        )),
        "repo_file" if !root.join(path).is_file() => {
            Err(format!("repo_file evidence does not exist: {path}"))
        }
        "repo_file" => Ok(()),
        "local_artifact" if relative.starts_with("internal") => Ok(()),
        "local_artifact" => Err(format!("local_artifact must live under internal/: {path}")),
        _ => Err(format!("invalid reachability {reach:?}")),
    }
}

#[test]
fn local_artifacts_do_not_break_portable_contract_gates() {
    let empty = Path::new("not-a-real-evidence-root");
    assert!(validate_evidence_path(empty, "local_artifact", "internal/evidence/run.json").is_ok());
    assert!(validate_evidence_path(empty, "repo_file", "internal/evidence/run.json").is_err());
    assert!(validate_evidence_path(empty, "repo_file", "missing.json").is_err());
    assert!(validate_evidence_path(empty, "local_artifact", "../other.json").is_err());
}

fn short_status(offline: &str, live: &str, recorded_version: Option<&str>) -> String {
    let live_tag = match live {
        "live_verified" => match recorded_version {
            Some(v) => format!("live ({v})"),
            None => "live".to_owned(),
        },
        "live_verified_older_version" => match recorded_version {
            Some(v) => format!("live-old ({v})"),
            None => "live-old".to_owned(),
        },
        "simulated_only" => "simulated".to_owned(),
        "not_applicable" => "n/a".to_owned(),
        "rejected_by_design" => "rejected".to_owned(),
        "blocked" => "blocked".to_owned(),
        "unverified" => "unverified".to_owned(),
        other => panic!("unexpected liveStatus {other:?}"),
    };
    let offline_tag = match offline {
        "passed" => "offline:pass",
        "not_applicable" => "offline:n/a",
        "rejected_by_design" => "offline:rejected",
        "missing" => "offline:missing",
        other => panic!("unexpected offlineStatus {other:?}"),
    };
    format!("{offline_tag} / {live_tag}")
}

fn render_audit_doc(matrix: &Value) -> String {
    let mut out = String::new();
    let audited_date = matrix["auditedDate"].as_str().unwrap_or("unknown");
    let capabilities = matrix["capabilities"]
        .as_array()
        .expect("capabilities array");
    let providers = matrix["providers"].as_array().expect("providers array");
    let checks = matrix["checks"].as_array().expect("checks array");

    out.push_str(
        "<!-- @generated by rust/crates/pharos-hitl/tests/provider_matrix_doc.rs — do not edit by hand. -->\n\
         <!-- Regenerate: PHAROS_BLESS_PROVIDER_MATRIX=1 cargo test -p pharos-hitl --test provider_matrix_doc -->\n\
         \n\
         # Provider Support & Evidence Audit — Generated from `regression-matrix.json`\n\
         \n",
    );
    writeln!(
        out,
        "Audited date: **{audited_date}**. Source of truth: [`docs/providers/regression-matrix.json`](regression-matrix.json).\n\
         This document is verified by `rust/crates/pharos-hitl/tests/provider_matrix_doc.rs` in the default\n\
         `cargo test --workspace` gate: every declared source path, `repo_file` evidence path, status classification,\n\
         and markdown table must stay in sync with the repository. Local run artifacts under\n\
         `internal/` are recorded as `local_artifact`, not checkout requirements. Inspect their\n\
         availability and content hashes with `python3 Scripts/provider-regression.py evidence --strict`.\n"
    )
    .expect("write header");

    out.push_str(
        "## Status legend\n\
         \n\
         - `offline:pass` — Offline unit/contract/golden tests cover the implemented contract.\n\
         - `offline:rejected` — Transport explicitly rejects the capability by design (verified by offline test).\n\
         - `offline:n/a` — Capability does not apply to this transport/component.\n\
         - `live (<ver>)` — Recorded real provider evidence on `<ver>` for the stated scenario; not acceptance of other versions.\n\
         - `live-old (<ver>)` — Real provider evidence exists only for an older CLI/protocol version (`<ver>`); NOT extrapolated to newer installed versions.\n\
         - `simulated` — Verified only with mocks/test doubles/protocol probes; NOT real provider acceptance.\n\
         - `blocked` — Live verification blocked by environment, auth/OAuth, account quota, HTTP 402, or OS permissions.\n\
         - `unverified` — No real provider evidence for the current contract.\n\
         - `n/a` — Not applicable.\n\
         \n\
         ## Matrix overview (Provider / Transport × 6 Capability Dimensions)\n\
         \n",
    );

    out.push_str("| Provider | Transport | Baseline CLI |");
    for cap in capabilities {
        write!(out, " {} |", cap["label"].as_str().unwrap()).expect("cap header");
    }
    out.push_str("\n|---|---|---|");
    for _ in capabilities {
        out.push_str("---|");
    }
    out.push('\n');

    for provider in providers {
        let display = provider["display"].as_str().unwrap();
        let id = provider["id"].as_str().unwrap();
        let transport = provider["transport"].as_str().unwrap();
        let baseline = provider["baselineVersion"].as_str().unwrap_or("—");
        write!(
            out,
            "| **{display}** (`{id}`) | `{transport}` | `{baseline}` |"
        )
        .expect("provider row");
        for cap in capabilities {
            let cap_id = cap["id"].as_str().unwrap();
            let cell = &provider["cells"][cap_id];
            let rendered = short_status(
                cell["offlineStatus"].as_str().unwrap(),
                cell["liveStatus"].as_str().unwrap(),
                cell["recordedVersion"].as_str(),
            );
            write!(out, " {rendered} |").expect("cell");
        }
        out.push('\n');
    }

    out.push_str("\n## Cell-by-cell provenance & evidence index\n\n");
    let mut unreachable_entries: Vec<(String, String, String, String)> = Vec::new();

    for provider in providers {
        let display = provider["display"].as_str().unwrap();
        let id = provider["id"].as_str().unwrap();
        let transport = provider["transport"].as_str().unwrap();
        let adapter_choice = provider["sessionAdapterChoice"]
            .as_str()
            .unwrap_or("unwired / mapper-only");
        writeln!(
            out,
            "### {display} (`{id}` · `{transport}` · `--session-adapter {adapter_choice}`)\n"
        )
        .expect("provider heading");
        out.push_str("| Capability | Offline | Live | Version / Date | Implementation | Evidence (with reachability) | Notes |\n");
        out.push_str("|---|---|---|---|---|---|---|\n");
        for cap in capabilities {
            let cap_id = cap["id"].as_str().unwrap();
            let cap_label = cap["label"].as_str().unwrap();
            let cell = &provider["cells"][cap_id];
            let offline = cell["offlineStatus"].as_str().unwrap();
            let live = cell["liveStatus"].as_str().unwrap();
            let ver = cell["recordedVersion"].as_str().unwrap_or("—");
            let date = cell["liveDate"].as_str().unwrap_or("—");
            let impls = cell["implementationPaths"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>();
            let impl_str = if impls.is_empty() {
                "—".to_owned()
            } else {
                impls.join(", ")
            };
            let ev_list = cell["evidence"].as_array().unwrap();
            let ev_rendered: Vec<String> = ev_list
                .iter()
                .map(|ev| {
                    let path = ev["path"].as_str().unwrap();
                    let reach = ev["reachability"].as_str().unwrap();
                    let kind = ev["kind"].as_str().unwrap();
                    let note = ev["note"].as_str().unwrap_or("");
                    if reach == "external_unreachable" {
                        unreachable_entries.push((
                            id.to_owned(),
                            cap_id.to_owned(),
                            path.to_owned(),
                            note.to_owned(),
                        ));
                        format!("`{path}` (`{kind}`, **unreachable on this host**)")
                    } else {
                        format!("`{path}` (`{kind}`)")
                    }
                })
                .collect();
            let ev_str = if ev_rendered.is_empty() {
                "—".to_owned()
            } else {
                ev_rendered.join("; ")
            };
            let summary = cell["summary"].as_str().unwrap().replace('|', "\\|");
            writeln!(
                out,
                "| {cap_label} | `{offline}` | `{live}` | `{ver}` / `{date}` | {impl_str} | {ev_str} | {summary} |"
            )
            .expect("detail row");
        }
        out.push('\n');
    }

    out.push_str("## Unreachable historical evidence paths (explicitly audited)\n\n");
    if unreachable_entries.is_empty() {
        out.push_str("- None.\n\n");
    } else {
        out.push_str(
            "| Provider | Capability | Historical path | Audit note |\n|---|---|---|---|\n",
        );
        for (pid, cap, path, note) in &unreachable_entries {
            let escaped = note.replace('|', "\\|");
            writeln!(out, "| `{pid}` | `{cap}` | `{path}` | {escaped} |").expect("unreachable row");
        }
        out.push('\n');
    }

    let offline_count = checks
        .iter()
        .filter(|c| c["tier"].as_str() != Some("live_probe"))
        .count();
    let live_count = checks
        .iter()
        .filter(|c| c["tier"].as_str() == Some("live_probe"))
        .count();
    writeln!(
        out,
        "## Registered regression checks\n\n\
         - Total registered checks in `regression-matrix.json`: **{}** (**{}** default-runnable offline checks, **{}** opt-in live probes).\n\
         - Run offline regression by filter: `python3 scripts/provider-regression.py run --provider <id> --capability <cap>`.\n\
         - Run CLI version drift check: `python3 scripts/provider-regression.py versions`.\n\
         - Compare before/after upgrade reports: `python3 scripts/provider-regression.py compare <before.json> <after.json>`.\n\
         - Run mutation/regression detection self-proof: `python3 scripts/provider-regression.py verify-detection`.\n",
        checks.len(),
        offline_count,
        live_count
    )
    .expect("checks summary");

    out
}

#[test]
fn regression_matrix_is_complete_and_honest() {
    let root = repo_root();
    let matrix = load_matrix();
    let sidecar = load_sidecar();

    let cap_ids: Vec<&str> = matrix["capabilities"]
        .as_array()
        .expect("capabilities[]")
        .iter()
        .map(|c| c["id"].as_str().expect("capability id"))
        .collect();
    assert_eq!(
        cap_ids, REQUIRED_CAPABILITIES,
        "regression-matrix.json must cover all 6 capability dimensions in canonical order"
    );

    let providers = matrix["providers"].as_array().expect("providers[]");
    assert!(
        providers.len() >= 10,
        "expected full provider/transport roster"
    );

    let mut seen_ids = BTreeSet::new();
    let mut seen_live_evidence_keys = BTreeSet::new();

    for provider in providers {
        let pid = provider["id"].as_str().expect("provider.id");
        assert!(seen_ids.insert(pid), "duplicate provider id {pid}");
        assert!(
            provider["transport"]
                .as_str()
                .is_some_and(|t| !t.is_empty()),
            "{pid}: transport must be non-empty"
        );

        if let Some(hitl_key) = provider["hitlCapabilitiesKey"].as_str() {
            assert!(
                hitl_capabilities_for(hitl_key).is_some(),
                "{pid}: hitlCapabilitiesKey {hitl_key:?} missing from hitl_capabilities_for"
            );
        }
        if let Some(le_key) = provider["liveEvidenceKey"].as_str() {
            assert!(
                sidecar["providers"].get(le_key).is_some(),
                "{pid}: liveEvidenceKey {le_key:?} missing from docs/providers/live-evidence.json"
            );
            seen_live_evidence_keys.insert(le_key);
        }

        for path_val in provider["implementationPaths"]
            .as_array()
            .expect("provider.implementationPaths")
        {
            let rel = path_val.as_str().expect("path string");
            assert!(
                root.join(rel).is_file(),
                "{pid}: implementationPath does not exist: {rel}"
            );
        }

        let cells = provider["cells"].as_object().expect("provider.cells");
        assert_eq!(
            cells.len(),
            REQUIRED_CAPABILITIES.len(),
            "{pid}: cells must cover every capability dimension"
        );

        for cap_id in REQUIRED_CAPABILITIES {
            let cell = cells
                .get(*cap_id)
                .unwrap_or_else(|| panic!("{pid}: missing cell {cap_id}"));
            let offline = cell["offlineStatus"]
                .as_str()
                .unwrap_or_else(|| panic!("{pid}.{cap_id}: missing offlineStatus"));
            let live = cell["liveStatus"]
                .as_str()
                .unwrap_or_else(|| panic!("{pid}.{cap_id}: missing liveStatus"));
            assert!(
                ALLOWED_OFFLINE_STATUSES.contains(&offline),
                "{pid}.{cap_id}: invalid offlineStatus {offline:?}"
            );
            assert!(
                ALLOWED_LIVE_STATUSES.contains(&live),
                "{pid}.{cap_id}: invalid liveStatus {live:?}"
            );
            assert!(
                cell["summary"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
                "{pid}.{cap_id}: summary must not be blank"
            );

            for path_val in cell["implementationPaths"]
                .as_array()
                .expect("cell.implementationPaths")
            {
                let rel = path_val.as_str().expect("path string");
                assert!(
                    root.join(rel).is_file(),
                    "{pid}.{cap_id}: implementationPath does not exist: {rel}"
                );
            }

            let evidence = cell["evidence"].as_array().expect("cell.evidence");
            let mut has_real_evidence = false;
            let mut has_simulated_evidence = false;
            for ev in evidence {
                let path = ev["path"].as_str().expect("evidence.path");
                let reach = ev["reachability"].as_str().expect("evidence.reachability");
                let kind = ev["kind"].as_str().expect("evidence.kind");
                let note = ev["note"].as_str().expect("evidence.note");
                assert!(
                    !note.trim().is_empty(),
                    "{pid}.{cap_id}: evidence {path} must have a note"
                );
                validate_evidence_path(&root, reach, path)
                    .unwrap_or_else(|error| panic!("{pid}.{cap_id}: {error}"));
                if kind == "real_provider" {
                    has_real_evidence = true;
                }
                if kind == "simulated" {
                    has_simulated_evidence = true;
                }
            }

            if matches!(live, "live_verified" | "live_verified_older_version") {
                assert!(
                    cell["recordedVersion"]
                        .as_str()
                        .is_some_and(|v| !v.is_empty()),
                    "{pid}.{cap_id}: {live} requires recordedVersion"
                );
                assert!(
                    cell["liveDate"].as_str().is_some_and(|d| !d.is_empty()),
                    "{pid}.{cap_id}: {live} requires liveDate"
                );
                assert!(
                    has_real_evidence,
                    "{pid}.{cap_id}: {live} cannot be claimed without kind=real_provider evidence"
                );
            }
            if live == "simulated_only" {
                assert!(
                    has_simulated_evidence,
                    "{pid}.{cap_id}: simulated_only must reference simulated evidence"
                );
            }
        }
    }

    // Every provider in live-evidence.json must be accounted for in regression-matrix.json.
    for key in sidecar["providers"].as_object().unwrap().keys() {
        assert!(
            seen_live_evidence_keys.contains(key.as_str()),
            "docs/providers/live-evidence.json provider {key:?} is missing from regression-matrix.json"
        );
    }

    // Checks must reference known providers (or "all") and known capabilities.
    let checks = matrix["checks"].as_array().expect("checks[]");
    assert!(!checks.is_empty(), "checks[] must not be empty");
    let mut seen_check_ids = BTreeSet::new();
    for check in checks {
        let cid = check["id"].as_str().expect("check.id");
        assert!(seen_check_ids.insert(cid), "duplicate check id {cid}");
        let pid = check["provider"].as_str().expect("check.provider");
        assert!(
            pid == "all" || seen_ids.contains(pid),
            "check {cid} references unknown provider {pid}"
        );
        let cap = check["capability"].as_str().expect("check.capability");
        assert!(
            REQUIRED_CAPABILITIES.contains(&cap),
            "check {cid} references unknown capability {cap}"
        );
    }
}

#[test]
fn support_audit_doc_matches_regression_matrix() {
    let matrix = load_matrix();
    let expected = render_audit_doc(&matrix);
    let path = audit_doc_path();

    if env::var("PHAROS_BLESS_PROVIDER_MATRIX").as_deref() == Ok("1") {
        fs::write(&path, &expected).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
        eprintln!("blessed {}", path.display());
        return;
    }

    let actual = fs::read_to_string(&path).unwrap_or_default();
    if actual != expected {
        let exp_lines: Vec<&str> = expected.lines().collect();
        let act_lines: Vec<&str> = actual.lines().collect();
        let first_diff = exp_lines
            .iter()
            .zip(act_lines.iter())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| exp_lines.len().min(act_lines.len()));
        panic!(
            "{} drifted from docs/providers/regression-matrix.json (first differing line {}).\n\
             expected: {:?}\n\
             committed: {:?}\n\
             Re-bless with:\n  PHAROS_BLESS_PROVIDER_MATRIX=1 cargo test -p pharos-hitl --test provider_matrix_doc",
            path.display(),
            first_diff + 1,
            exp_lines.get(first_diff).unwrap_or(&"<eof>"),
            act_lines.get(first_diff).unwrap_or(&"<eof>"),
        );
    }
}

/// Negative / mutation proof: breaking vendor wire shapes (simulating an
/// incompatible CLI upgrade) MUST be caught deterministically by the mappers
/// instead of silently producing empty cards or fabricated replies.
#[test]
fn protocol_upgrade_mutations_are_detected_not_silently_accepted() {
    // 1. Codex upgrade mutation: `questions` renamed to `prompts` must NOT map silently.
    let mutated_codex = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "item/tool/requestUserInput",
        "params": {
            "prompts": [{"id": "q1", "question": "Pick one", "options": [{"label": "a"}]}]
        }
    });
    assert!(
        map_question_inbound(QuestionProvider::Codex, &mutated_codex, "s-codex").is_none(),
        "mutated Codex requestUserInput without questions[] must be rejected"
    );

    // 2. DSH golden mutation: real 0.2.2-rc.1 question-batch with `questions` removed must fail.
    let dsh_raw = fs::read_to_string(fixtures_root().join("dsh/0.2.2-rc.1/question-batch.json"))
        .expect("read dsh golden");
    let mut mutated_dsh: Value = serde_json::from_str(&dsh_raw).expect("parse dsh golden");
    assert!(
        map_question_inbound(QuestionProvider::Dsh, &mutated_dsh, "s-dsh").is_some(),
        "unmutated DSH golden must pass as control"
    );
    mutated_dsh["request"]
        .as_object_mut()
        .unwrap()
        .remove("questions");
    assert!(
        map_question_inbound(QuestionProvider::Dsh, &mutated_dsh, "s-dsh").is_none(),
        "mutated DSH golden missing request.questions must be caught"
    );

    // 3. Claude upgrade mutation: control AskUserQuestion passes, but renaming `input.questions`
    // to `input.prompts` (simulating a breaking schema upgrade) MUST be rejected.
    let valid_claude = json!({
        "type": "control_request",
        "request_id": "req-ctrl-1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "input": {"questions": [{"question": "Pick?", "options": [{"label": "A"}]}]}
        }
    });
    assert!(
        map_question_inbound(QuestionProvider::ClaudeCode, &valid_claude, "s-claude").is_some(),
        "unmutated Claude AskUserQuestion control_request must pass as control"
    );
    let mutated_claude = json!({
        "type": "control_request",
        "request_id": "req-mut-1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "input": {"prompts": [{"question": "Pick?", "options": [{"label": "A"}]}]}
        }
    });
    assert!(
        map_question_inbound(QuestionProvider::ClaudeCode, &mutated_claude, "s-claude").is_none(),
        "mutated Claude AskUserQuestion without input.questions must be rejected"
    );

    // 4. Cursor ACP upgrade mutation: renamed method `cursor/prompt_v2` must NOT map silently.
    let mutated_cursor = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "cursor/prompt_v2",
        "params": {
            "questions": [{"id": "q1", "prompt": "Color?", "options": [{"id": "opt_r", "label": "Red"}]}]
        }
    });
    assert!(
        map_question_inbound(QuestionProvider::CursorAcp, &mutated_cursor, "s-cursor").is_none(),
        "mutated Cursor ACP method name must not silently map"
    );

    // 5. AGY elicitation gate: uncaptured elicitation/create must stay rejected (never fabricated).
    let agy_elicitation = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "elicitation/create",
        "params": {"message": "Enter value", "requestedSchema": {"type": "object", "properties": {"x": {"type": "string"}}}}
    });
    assert!(
        map_question_inbound(QuestionProvider::AgyAcp, &agy_elicitation, "s-agy").is_none(),
        "AGY elicitation must remain gated off until a real frame is captured"
    );
    let agy_out = map_outbound(
        QuestionProvider::AgyAcp,
        &pharos_api::NativeRef::new(
            pharos_api::Provider::Antigravity,
            pharos_api::Transport::AcpStdio,
            "elicitation/create",
        ),
        &[],
        &[],
        QuestionAnswerDisposition::Answered,
    );
    assert!(
        agy_out.get("error").is_some(),
        "AGY outbound elicitation must return explicit error envelope, got {agy_out}"
    );
}
