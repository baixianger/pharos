use pharos_server::{
    TenantCatalog, TenantId,
    superagent::{
        BusinessPort, Call, Coordinator, ModelPort, Scope, ToolOutcome, Turn,
        rig_adapter::RigModelPort,
    },
};
use rig_core::{completion::ToolDefinition, providers::openai::OpenAIConfig};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

struct Fixture;
impl BusinessPort for Fixture {
    fn execute(&mut self, _: &Scope, _: &str, call: &Call) -> ToolOutcome {
        let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
        if call.name == "read_fixture" && args == json!({"name":"synthetic.txt"}) {
            ToolOutcome::Complete("fn add(a: i32, b: i32) -> i32 { a - b }".into())
        } else {
            ToolOutcome::Complete("Invalid fixture request".into())
        }
    }
}
struct Counted {
    inner: RigModelPort,
    calls: u32,
}
impl ModelPort for Counted {
    fn turn(&mut self, scope: &Scope, history: &[String]) -> Result<Turn, String> {
        self.calls += 1;
        let result = self.inner.turn(scope, history);
        if let Err(ref error) = result {
            let category = if error.contains("403") {
                "http_403"
            } else if error.contains("429") {
                "http_429"
            } else {
                "other_model_error"
            };
            eprintln!("model_error_category={category}");
        }
        result
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join("internal/evidence/2026-11-22-superagent-opencode-go")
        .join(format!("fixture-{}", uuid::Uuid::new_v4()));
    let catalog = TenantCatalog::initialize(&root)?;
    let runtime = catalog.bootstrap(&TenantId::parse("synthetic")?)?;
    let mut coordinator = Coordinator::initialize(&runtime)?;
    let run = coordinator.enqueue("synthetic", "agent", "principal", "input", "Read synthetic.txt with the tool, identify the bug in add, and give the corrected one-line function.", 3, 1)?;
    let lease = coordinator.acquire(&run)?;
    let mut headers = rig_reqwest::reqwest::header::HeaderMap::new();
    headers.insert(
        "x-opencode-session",
        "ses_pharos_superagent_synthetic_20261122".parse()?,
    );
    let http = rig_reqwest::reqwest::Client::builder()
        .retry(rig_reqwest::reqwest::retry::never())
        .user_agent("pharos-superagent/0.1")
        .default_headers(headers)
        .build()?;
    let provider = OpenAIConfig::new(std::env::var("OPENCODE_API_KEY")?)
        .with_base_url("https://opencode.ai/inference/go/openai/v1")
        .connect(rig_reqwest::ReqwestClient::from(http));
    let mut model = Counted {
        calls: 0,
        inner: RigModelPort {
            model: provider.chat("glm-5.3-flash").erase(),
            tools: vec![ToolDefinition::new(
                "read_fixture".try_into()?,
                "Read the single synthetic fixture",
                json!({"type":"object","properties":{"name":{"type":"string","enum":["synthetic.txt"]}},"required":["name"],"additionalProperties":false}),
            )],
            instructions:
                "Use the provided tool before answering. Only the named synthetic fixture exists."
                    .into(),
            max_tokens: 1024,
            timeout: Duration::from_secs(90),
        },
    };
    for _ in 0..3 {
        coordinator.run_turn(&lease, &mut model)?;
        let status = coordinator.status(&run)?;
        println!(
            "calls={} status={} operations={:?}",
            model.calls,
            status,
            coordinator.operations(&run)?
        );
        if status != "running" {
            break;
        }
        while coordinator.execute_next(&lease, &mut Fixture)? {}
        // Reopen the actual tenant database before continuing the model conversation.
        drop(coordinator);
        coordinator = Coordinator::open(&runtime)?;
    }
    let db = runtime.open_database()?;
    let receipts: i64 = db.query_row(
        "SELECT count(*) FROM sa_tool WHERE run=?1 AND state='complete' AND receipt=?2",
        rusqlite::params![run, "fn add(a: i32, b: i32) -> i32 { a - b }"],
        |r| r.get(0),
    )?;
    let final_messages: i64 = db.query_row(
        "SELECT count(*) FROM sa_message WHERE run=?1 AND kind='assistant'",
        [&run],
        |r| r.get(0),
    )?;
    let final_body: String = db.query_row("SELECT body FROM sa_message WHERE run=?1 AND kind='assistant' ORDER BY seq DESC LIMIT 1", [&run], |r| r.get(0)).unwrap_or_default();
    let corrected_add = final_body.contains("a + b");
    println!(
        "fixture={} calls={} status={} durable_receipts={} assistant_messages={} corrected_add={} usage=not_exposed_by_adapter",
        root.display(),
        model.calls,
        coordinator.status(&run)?,
        receipts,
        final_messages,
        corrected_add
    );
    if coordinator.status(&run)? != "complete" || receipts != 1 || model.calls < 2 || !corrected_add
    {
        std::process::exit(1);
    }
    Ok(())
}
