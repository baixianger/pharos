//! Generated provider-capability table (t255u).
//!
//! `docs/providers/CAPABILITIES.md` is rendered from the live Rust flags —
//! `pharos_api::hitl_capabilities_for` / `ProviderHitlCapabilities`, the same
//! values the web UI reads — merged with the committed golden-fixture index and
//! the `docs/providers/live-evidence.json` sidecar. This test runs in the normal
//! `cargo test --workspace` gates and fails if the committed doc drifts from the
//! code/sidecar, so no hand-maintained capability matrix can go stale.
//!
//! Intentional updates:
//!
//! ```text
//! PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc
//! ```
//!
//! The doc itself documents this bless path, the golden fixture location and the
//! opt-in live regression suite.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use pharos_api::{ProviderHitlCapabilities, hitl_capabilities_for};
use serde_json::Value;

#[path = "support/live_evidence.rs"]
mod live_evidence;

use live_evidence::{
    capabilities_doc_path, fixtures_root, load_sidecar, provider as sidecar_provider,
};

/// One row of the generated table. `key` is the `hitl_capabilities_for` lookup;
/// display/transport/notes are presentation only.
struct ProviderSpec {
    key: &'static str,
    display: &'static str,
    transport: &'static str,
    note: &'static str,
}

const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        key: "codex",
        display: "Codex app-server",
        transport: "json-rpc-stdio",
        note: "Question/approval frames are schema-documented; no real captured frame yet (see fixtures PENDING).",
    },
    ProviderSpec {
        key: "dsh",
        display: "DeepSeek Harness (dsh)",
        transport: "event-waterfall",
        note: "Real captured frames replayed in normal gates; approvals only allow-once/reject/cancel.",
    },
    ProviderSpec {
        key: "claude",
        display: "Claude Code",
        transport: "tool-callback",
        note: "Published CLI/SDK wire only; no `claude` CLI installed, so no live frame.",
    },
    ProviderSpec {
        key: "cursor-acp",
        display: "Cursor ACP",
        transport: "acp-stdio",
        note: "Separate transport from Cursor argv; option ids preserved, documented envelope, capture pending.",
    },
    ProviderSpec {
        key: "cursor",
        display: "Cursor argv",
        transport: "argv",
        note: "`agent --print` has no request/reply channel: every HITL flag is false by evidence.",
    },
    ProviderSpec {
        key: "agy",
        display: "Antigravity (agy)",
        transport: "acp-stdio",
        note: "Permission approvals only; question elicitation stays gated off until a real frame is captured.",
    },
    ProviderSpec {
        key: "mcp",
        display: "MCP elicitation",
        transport: "json-schema-form",
        note: "Form/url mapper only; form mode never carries secrets.",
    },
];

/// Dialog kinds the verification matrix reports. `question-batch` is not a
/// separate cell: a real batch fixture projects onto the single/multi/free cells.
const DIALOG_KINDS: &[&str] = &[
    "approval-request",
    "question-single",
    "question-multi",
    "question-free",
    "question-secret",
    "todo",
    "goal",
];

struct GoldenVersion {
    provider: String,
    version: String,
    captured_date: String,
    captured_timezone: String,
    captured_from: String,
    files: Vec<(String, Vec<String>, String)>,
}

struct Fixtures {
    versions: Vec<GoldenVersion>,
    pending: Vec<String>,
}

impl Fixtures {
    fn load() -> Self {
        let root = fixtures_root();
        let mut provider_dirs: Vec<PathBuf> = fs::read_dir(&root)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", root.display()))
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        provider_dirs.sort();

        let mut versions = Vec::new();
        let mut pending = Vec::new();
        for provider_dir in provider_dirs {
            let provider_name = provider_dir
                .file_name()
                .and_then(|name| name.to_str())
                .expect("provider dir has a name")
                .to_owned();
            assert!(
                PROVIDERS.iter().any(|spec| spec.key == provider_name),
                "fixture dir {provider_name}/ has no provider row in capabilities_doc.rs; \
                 add the provider to the generated table before adding fixtures"
            );
            let has_pending = provider_dir.join("PENDING.md").is_file();
            let mut version_dirs: Vec<PathBuf> = fs::read_dir(&provider_dir)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", provider_dir.display()))
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            version_dirs.sort();
            if version_dirs.is_empty() {
                assert!(
                    has_pending,
                    "fixtures/providers/{provider_name}/ has no version dir and no PENDING.md; \
                     either it is pending by design (document why) or it is missing fixtures"
                );
                pending.push(provider_name);
                continue;
            }
            for version_dir in &version_dirs {
                let manifest_path = version_dir.join("manifest.json");
                let raw = fs::read_to_string(&manifest_path).unwrap_or_else(|error| {
                    panic!(
                        "{}: every golden fixture dir needs a manifest.json with provenance \
                         (capture origin path, CLI version, date): {error}",
                        manifest_path.display()
                    )
                });
                let manifest: Value = serde_json::from_str(&raw).unwrap_or_else(|error| {
                    panic!("{} is not valid JSON: {error}", manifest_path.display())
                });
                assert_eq!(
                    manifest["provider"],
                    provider_name,
                    "{}: provider must match its directory",
                    manifest_path.display()
                );
                let version = version_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .expect("version dir has a name")
                    .to_owned();
                let cli_version = manifest["cliVersion"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{}: missing cliVersion", manifest_path.display()))
                    .to_owned();
                assert_eq!(
                    version,
                    cli_version,
                    "{}: version dir must equal manifest cliVersion",
                    manifest_path.display()
                );
                let captured_date = manifest["capturedDate"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{}: missing capturedDate", manifest_path.display()))
                    .to_owned();
                let captured_timezone = manifest["capturedTimezone"]
                    .as_str()
                    .unwrap_or("Europe/Copenhagen")
                    .to_owned();
                let captured_from = manifest["capturedFrom"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_owned();
                let mut files = Vec::new();
                for fixture in manifest["fixtures"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{}: missing fixtures[]", manifest_path.display()))
                {
                    let file = fixture["file"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("{}: fixture missing file", manifest_path.display())
                        })
                        .to_owned();
                    assert!(
                        version_dir.join(&file).is_file(),
                        "{}: manifest lists missing fixture {file}",
                        manifest_path.display()
                    );
                    let mut kinds: Vec<String> = fixture["projects"]
                        .as_array()
                        .map(|kinds| {
                            kinds
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    kinds.sort();
                    kinds.dedup();
                    let capture = fixture["capture"].as_str().unwrap_or("unknown").to_owned();
                    files.push((file, kinds, capture));
                }
                assert!(
                    !files.is_empty(),
                    "{}: manifest lists no fixtures",
                    manifest_path.display()
                );
                versions.push(GoldenVersion {
                    provider: provider_name.clone(),
                    version,
                    captured_date,
                    captured_timezone,
                    captured_from,
                    files,
                });
            }
        }

        let mut fixtures = Self { versions, pending };
        fixtures
            .versions
            .sort_by(|a, b| (&a.provider, &a.version).cmp(&(&b.provider, &b.version)));
        fixtures.pending.sort();
        fixtures
    }

    fn has_golden(&self, provider: &str, kind: &str) -> bool {
        self.versions
            .iter()
            .filter(|version| version.provider == provider)
            .any(|version| {
                version
                    .files
                    .iter()
                    .any(|(_, kinds, _)| kinds.iter().any(|projected| projected == kind))
            })
    }
}

fn flag(on: bool) -> &'static str {
    if on { "yes" } else { "—" }
}

fn cell(value: Option<&str>) -> &str {
    value.unwrap_or("—")
}

fn supports_kind(
    caps: &ProviderHitlCapabilities,
    provider: &str,
    kind: &str,
    fixtures: &Fixtures,
) -> bool {
    match kind {
        "approval-request" => {
            let approvals = &caps.approvals;
            approvals.allow_once
                || approvals.allow_session
                || approvals.allow_always
                || approvals.deny
                || approvals.cancel
        }
        "question-single" => caps.questions.single,
        "question-multi" => caps.questions.multi,
        "question-free" => caps.questions.free_text || caps.questions.other,
        "question-secret" => caps.questions.secret,
        // Todo/goal frames are provider activity, not a HITL question flag. They
        // only appear as verified when a real captured frame is replayed.
        "todo" | "goal" => fixtures.has_golden(provider, kind),
        other => panic!("unknown dialog kind {other}"),
    }
}

fn verification_cell(
    caps: &ProviderHitlCapabilities,
    provider: &str,
    kind: &str,
    fixtures: &Fixtures,
    sidecar: &Value,
) -> &'static str {
    let live: BTreeSet<String> = live_evidence::live_kinds(sidecar, provider)
        .into_iter()
        .collect();
    if live.contains(kind) {
        "live"
    } else if fixtures.has_golden(provider, kind) {
        "golden"
    } else if supports_kind(caps, provider, kind, fixtures) {
        "unit"
    } else {
        "—"
    }
}

fn render(fixtures: &Fixtures, sidecar: &Value) -> String {
    let mut out = String::new();
    let caps: Vec<(&ProviderSpec, ProviderHitlCapabilities)> = PROVIDERS
        .iter()
        .map(|spec| {
            let caps = hitl_capabilities_for(spec.key).unwrap_or_else(|| {
                panic!(
                    "hitl_capabilities_for(\"{}\") returned None; every documented provider \
                     must have live flags",
                    spec.key
                )
            });
            (spec, caps)
        })
        .collect();

    out.push_str(
        "<!-- @generated by rust/crates/pharos-hitl/tests/capabilities_doc.rs — do not edit by hand. -->\n\
         <!-- Regenerate: PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc -->\n\
         \n\
         # Provider HITL capabilities — generated from the code\n\
         \n\
         Source of truth: `hitl_capabilities_for(provider)` / `ProviderHitlCapabilities` in\n\
         `rust/crates/pharos-api/src/lib.rs` — the same flags the web UI reads. This file is\n\
         generated by `rust/crates/pharos-hitl/tests/capabilities_doc.rs`, which runs in the\n\
         normal `cargo test --workspace` gates and **fails if this doc drifts** from the code\n\
         or from `docs/providers/live-evidence.json`. Do not hand-edit the tables: change the\n\
         flags (or the sidecar) and re-bless.\n\
         \n\
         Pharos's contract is the **union** of provider capabilities (「各通有无」): approvals\n\
         and questions are separate families, every provider maps only what it actually has,\n\
         and an unsupported control is never invented on the wire. Cursor ACP and Cursor argv\n\
         are deliberately split (different transports); Antigravity question elicitation stays\n\
         gated off until a real agy frame is captured.\n\
         \n\
         ## Legend\n\
         \n\
         - `yes` — flag on: the provider can express the control and adapters must emit it.\n\
         - `—` — flag off: the UI must not show the control and adapters never invent it.\n\
         - Verification tiers, per provider × dialog kind in the matrix below:\n\
         - `unit` — the documented wire shape is covered by unit tests (`pharos-hitl::provider_questions`).\n\
         - `golden` — a **real captured native frame** is replayed in the normal gates (fixtures under `rust/crates/pharos-hitl/tests/fixtures/providers/<provider>/<cli-version>/`).\n\
         - `live` — verified end-to-end through Pharos on the provider's real channel by the opt-in live suite; each live cell carries date (Europe/Copenhagen), CLI version and the evidence path in the live-evidence table.\n\
         - `—` — not a supported dialog kind for that provider.\n\
         - The flag tables themselves are pinned by the drift test: they cannot silently diverge from the code the UI reads.\n\
         \n\
         ## Capability flags — approvals\n\
         \n\
         | Provider | Transport | A: allow once | A: allow session | A: allow always | A: deny | A: cancel | A: amendments |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for (spec, provider_caps) in &caps {
        let approvals = &provider_caps.approvals;
        writeln!(
            out,
            "| **{}** | `{}` | {} | {} | {} | {} | {} | {} |",
            spec.display,
            spec.transport,
            flag(approvals.allow_once),
            flag(approvals.allow_session),
            flag(approvals.allow_always),
            flag(approvals.deny),
            flag(approvals.cancel),
            flag(approvals.amendments),
        )
        .expect("write to String");
    }

    out.push_str(
        "\n## Capability flags — question selection & form\n\
         \n\
         | Provider | Q: single | Q: multi | Q: free text | Q: other | Q: secret | Q: form bool | Q: form number | Q: form enum | Q: form array | Q: batch |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (spec, provider_caps) in &caps {
        let questions = &provider_caps.questions;
        writeln!(
            out,
            "| **{}** | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            spec.display,
            flag(questions.single),
            flag(questions.multi),
            flag(questions.free_text),
            flag(questions.other),
            flag(questions.secret),
            flag(questions.form_bool),
            flag(questions.form_number),
            flag(questions.form_enum),
            flag(questions.form_array),
            flag(questions.batch),
        )
        .expect("write to String");
    }

    out.push_str(
        "\n## Capability flags — question intent & outcome\n\
         \n\
         | Provider | Q: intent plan-review | Q: intent confirm | Q: timeout | Q: skip | Q: option preview | Q: option description |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for (spec, provider_caps) in &caps {
        let questions = &provider_caps.questions;
        writeln!(
            out,
            "| **{}** | {} | {} | {} | {} | {} | {} |",
            spec.display,
            flag(questions.intent_plan_review),
            flag(questions.intent_confirm),
            flag(questions.timeout),
            flag(questions.skip),
            flag(questions.option_preview),
            flag(questions.option_description),
        )
        .expect("write to String");
    }

    out.push_str(
        "\n## Dialog-kind verification matrix\n\
         \n\
         `live` > `golden` > `unit`; a live cell also has golden provenance below.\n\
         \n\
         | Provider |",
    );
    for kind in DIALOG_KINDS {
        write!(out, " {kind} |").expect("write to String");
    }
    out.push_str("\n|---|");
    for _ in DIALOG_KINDS {
        out.push_str("---|");
    }
    out.push('\n');
    for (spec, provider_caps) in &caps {
        write!(out, "| **{}** |", spec.display).expect("write to String");
        for kind in DIALOG_KINDS {
            let tier = verification_cell(provider_caps, spec.key, kind, fixtures, sidecar);
            write!(out, " {tier} |").expect("write to String");
        }
        out.push('\n');
    }

    out.push_str(
        "\n## Live evidence\n\
         \n\
         Merged from `docs/providers/live-evidence.json`; filled only by the opt-in live suite\n\
         after an answer is delivered end-to-end on the real channel. Until the supervisor's\n\
         E2E run fills a provider, live-verified is honestly `no`.\n\
         \n\
         | Provider | Transport | Known CLI version | Captured real frame | Live-verified | Live date (Europe/Copenhagen) | Live CLI version | Live evidence | Notes |\n\
         |---|---|---|---|---|---|---|---|---|\n",
    );
    for (spec, _) in &caps {
        let known = cell(live_evidence::known_cli_version(sidecar, spec.key));
        let captured_date = live_evidence::capture_date(sidecar, spec.key);
        let captured_evidence = live_evidence::capture_evidence(sidecar, spec.key);
        let captured = match (captured_date, captured_evidence) {
            (Some(date), Some(path)) => format!("{date} — `{path}`"),
            (Some(date), None) => format!("{date} (evidence path missing)"),
            _ => "none — see fixtures PENDING".to_owned(),
        };
        let live = live_evidence::live_verified(sidecar, spec.key);
        let live_date = if live {
            cell(live_evidence::live_date(sidecar, spec.key)).to_owned()
        } else {
            "—".to_owned()
        };
        let live_cli = if live {
            cell(live_evidence::live_cli_version(sidecar, spec.key)).to_owned()
        } else {
            "—".to_owned()
        };
        let live_evidence = if live {
            live_evidence::live_evidence(sidecar, spec.key)
                .map(|path| format!("`{path}`"))
                .unwrap_or_else(|| "—".to_owned())
        } else {
            "—".to_owned()
        };
        writeln!(
            out,
            "| **{}** | `{}` | {} | {} | {} | {} | {} | {} | {} |",
            spec.display,
            spec.transport,
            known,
            captured,
            if live { "yes" } else { "no (pending E2E)" },
            live_date,
            live_cli,
            live_evidence,
            spec.note,
        )
        .expect("write to String");
    }

    out.push_str(
        "\n## Golden native-frame fixtures\n\
         \n\
         Real captured native frames live under\n\
         `rust/crates/pharos-hitl/tests/fixtures/providers/<provider>/<cli-version>/`.\n\
         Every fixture dir has a `manifest.json` (capture origin path, CLI version, capture\n\
         date/timezone, redactions) and a `SOURCE.md`; a batch frame keeps its authentic payload\n\
         and the manifest lists the dialog kinds it projects onto (it is never split into\n\
         synthetic standalone frames). Providers with no captured frame contain only a\n\
         `PENDING.md`: the replay test skips them and never fakes a capture.\n\
         \n",
    );
    if fixtures.versions.is_empty() {
        out.push_str("- (no golden fixture dirs present)\n");
    }
    for version in &fixtures.versions {
        writeln!(
            out,
            "### {} {}\n\
             \n\
             Captured {} ({}); origin `{}`.\n",
            version.provider,
            version.version,
            version.captured_date,
            version.captured_timezone,
            version.captured_from,
        )
        .expect("write to String");
        for (file, kinds, capture) in &version.files {
            writeln!(
                out,
                "- `{}` — from `{}` — replay projections: {}",
                file,
                capture,
                if kinds.is_empty() {
                    "(parse lock only)".to_owned()
                } else {
                    kinds
                        .iter()
                        .map(|kind| format!("`{kind}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            )
            .expect("write to String");
        }
        out.push('\n');
    }
    if !fixtures.pending.is_empty() {
        out.push_str("### Pending captures (intentionally no invented frames)\n\n");
        for provider in &fixtures.pending {
            writeln!(
                out,
                "- `{}` — no real captured frame in this workspace; see `fixtures/providers/{provider}/PENDING.md`.",
                provider
            )
            .expect("write to String");
        }
        out.push('\n');
    }

    out.push_str(
        "## How the goldens are replayed\n\
         \n\
         `cargo test -p pharos-hitl --test provider_fixtures` (part of the normal workspace\n\
         gates) maps every fixture through `map_question_inbound` / `map_approval_inbound` and\n\
         back through `map_outbound` / `map_approval_outbound`, asserting the normalized\n\
         contract and the exact native reply envelope (Codex `{answers:{id:{answers:[…]}}}` with\n\
         no `decision` field; dsh `{answers:[{id,selected:[…],custom?}]}` or `{cancelled:true}`;\n\
         Cursor ACP option ids; Claude text keys + comma-join). Secret answers are never stored:\n\
         they use `SECRET_ANSWER_PLACEHOLDER` (`•••• provided`). Todo/goal frames that have no\n\
         HITL mapper yet are stored and parse-locked so a CLI upgrade cannot silently change\n\
         their shape.\n\
         \n\
         ## Opt-in live regression suite\n\
         \n\
         The suite is **never** part of the default gates; it needs live vendor CLIs and a\n\
         running Pharos web server:\n\
         \n\
         ```text\n\
         PHAROS_LIVE_REGRESSION=1 ./scripts/provider-live-regression.sh\n\
         # optionally: --provider dsh --port 8899 --update\n\
         ```\n\
         \n\
         Per installed provider it records `--version`, induces each supported dialog type\n\
         through Pharos, verifies the answer is delivered on the real channel, and writes the\n\
         evidence to `~/personal/pharos-msg-test/provider-live-regression/<date>/<provider>/`.\n\
         On success it updates `docs/providers/live-evidence.json` and re-blesses this file\n\
         through the same `PHAROS_BLESS_CAPABILITIES=1` path — never by hand.\n\
         \n\
         ### Version-bump policy\n\
         \n\
         The suite compares every installed CLI's version with the version recorded in the\n\
         sidecar (`liveCliVersion`, falling back to `knownCliVersion`). A mismatch fails the run\n\
         with a prominent message and a non-zero exit; it is only accepted when the operator\n\
         sets `PHAROS_LIVE_ALLOW_VERSION_BUMP=1`, and the new version is recorded only together\n\
         with fresh live evidence. Versions are never silently overwritten.\n\
         \n\
         ## Blessing this file\n\
         \n\
         Intentional changes (flag edit, new fixture dir, live evidence):\n\
         \n\
         ```text\n\
         PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc\n\
         cargo test -p pharos-hitl --test capabilities_doc\n\
         ```\n\
         \n\
         The first command regenerates this file from the code + sidecar; the second proves the\n\
         drift gate is green again. The normal `cargo test --workspace` gate fails with a diff\n\
         if this step was forgotten.\n",
    );

    out
}

fn write_blessed(doc: &str) {
    let path = capabilities_doc_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", parent.display()));
    }
    fs::write(&path, doc)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    eprintln!("blessed {}", path.display());
}

fn validate_sidecar(sidecar: &Value) {
    let mut documented = BTreeSet::new();
    for spec in PROVIDERS {
        let _ = sidecar_provider(sidecar, spec.key);
        documented.insert(spec.key);
    }
    let sidecar_providers: BTreeSet<&str> = sidecar["providers"]
        .as_object()
        .expect("live-evidence sidecar providers must be an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        documented, sidecar_providers,
        "docs/providers/live-evidence.json and capabilities_doc.rs disagree about the provider set"
    );
}

#[test]
fn capabilities_doc_matches_live_flags() {
    let fixtures = Fixtures::load();
    let sidecar = load_sidecar();
    validate_sidecar(&sidecar);
    let expected = render(&fixtures, &sidecar);
    let path = capabilities_doc_path();

    if env::var("PHAROS_BLESS_CAPABILITIES").as_deref() == Ok("1") {
        write_blessed(&expected);
        return;
    }

    let actual = fs::read_to_string(&path).unwrap_or_default();
    if actual != expected {
        // Keep the would-be output in the failure message short but actionable.
        let expected_lines: Vec<&str> = expected.lines().collect();
        let actual_lines: Vec<&str> = actual.lines().collect();
        let first_diff = expected_lines
            .iter()
            .zip(actual_lines.iter())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected_lines.len().min(actual_lines.len()));
        panic!(
            "{} is out of date with hitl_capabilities_for / live-evidence.json \
             (first differing line {}).\n  expected: {:?}\n  committed: {:?}\n\
             Re-bless intentionally with:\n  PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc\n\
             Never hand-edit the generated tables.",
            path.display(),
            first_diff + 1,
            expected_lines
                .get(first_diff)
                .unwrap_or(&"<end of generated doc>"),
            actual_lines.get(first_diff).unwrap_or(&"<end of file>"),
        );
    }
}

#[test]
fn capability_providers_are_all_documented() {
    // The doc generator must cover exactly the roster the code advertises; a new
    // provider arm added without a row here fails loudly instead of vanishing.
    let mut documented = BTreeMap::new();
    for spec in PROVIDERS {
        assert!(
            hitl_capabilities_for(spec.key).is_some(),
            "documented provider {} has no hitl_capabilities_for arm",
            spec.key
        );
        documented.insert(spec.key, spec);
    }
    assert!(
        hitl_capabilities_for("definitely-not-a-provider").is_none(),
        "unknown providers must not inherit capability flags"
    );
    let fixtures = Fixtures::load();
    for key in documented.keys() {
        let has_fixture = fixtures
            .versions
            .iter()
            .any(|version| &version.provider == key)
            || fixtures.pending.iter().any(|pending| pending == key);
        assert!(
            has_fixture,
            "provider {key} must have a golden fixture dir or a documented PENDING.md"
        );
    }
}

/// Fixture paths must stay stable traits for later E2E refreshes: a version dir
/// without a manifest or a manifest pointing at a missing frame is a hard error.
#[test]
fn fixture_manifests_are_complete() {
    let fixtures = Fixtures::load();
    assert!(
        !fixtures.versions.is_empty(),
        "no golden fixtures found under {}",
        fixtures_root().display()
    );
    for version in &fixtures.versions {
        for (file, _, _) in &version.files {
            let path = fixtures_root()
                .join(&version.provider)
                .join(&version.version)
                .join(file);
            assert!(path.is_file(), "manifest lists missing {}", path.display());
        }
    }
    // Pending directories must not smuggle hand-written fixture JSON.
    for provider in &fixtures.pending {
        let dir = fixtures_root().join(provider);
        let json_files: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("read pending dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        assert!(
            json_files.is_empty(),
            "{} is marked pending but contains fixture JSON: {:?}; \
             a hand-written blob must never be promoted to a golden",
            dir.display(),
            json_files
        );
    }
}

#[test]
fn rendered_doc_has_no_unresolved_placeholders() {
    let fixtures = Fixtures::load();
    let sidecar = load_sidecar();
    let doc = render(&fixtures, &sidecar);
    for marker in ["{{", "TODO", "FIXME"] {
        assert!(
            !doc.contains(marker),
            "generated CAPABILITIES.md must not contain placeholder {marker:?}"
        );
    }
    assert!(doc.contains("PHAROS_BLESS_CAPABILITIES=1"));
    assert!(doc.contains("provider-live-regression.sh"));
}
