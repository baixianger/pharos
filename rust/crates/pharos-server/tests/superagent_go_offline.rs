#![cfg(feature = "superagent")]
use pharos_server::superagent::rig_adapter;
use rig_core::{
    completion::{CompletionRequest, Message, ToolDefinition},
    operation::Completion,
    providers::openai::OpenAIConfig,
    wire::{Body, Mode, Operation, Wire},
};
use serde_json::{Value, json};

// Synthetic transcript copied from the actual journal, including the provider call ID
// and exact Rig representation; no credentials or user content.
const USER: &str = r#"{"role":"user","content":[{"type":"text","text":"Read synthetic.txt with the tool, identify the bug in add, and give the corrected one-line function."}]}"#;
const ASSISTANT: &str = r#"{"role":"assistant","content":[{"type":"toolcall","id":{"provider":"chatcmpl-tool-b62199781724611b"},"function":{"name":"read_fixture","arguments":{"name":"synthetic.txt"}},"native":{"item":{"id":"chatcmpl-tool-b62199781724611b","type":"function","function":{"name":"read_fixture","arguments":"{\"name\": \"synthetic.txt\"}"}},"fingerprint":"fdf17e9ee77099fd"}}],"origin":{"api":"openai.chat","provider":"openai","model":"glm-5.3-flash","response_model":"glm-5.3-flash","response_id":"chatcmpl-a757843cf9845441b66597c1c2df3eae"},"stop":"tool_use"}"#;
const TOOL: &str = r#"{"role":"user","content":[{"type":"toolresult","call":{"provider":"chatcmpl-tool-b62199781724611b"},"name":"read_fixture","content":[{"type":"text","text":"fn add(a: i32, b: i32) -> i32 { a - b }"}]}]}"#;

#[test]
fn journal_history_deserializes_and_encodes_paired_tool_result() {
    let history: Vec<Message> = [USER, ASSISTANT, TOOL]
        .iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let Message::Assistant(assistant) = &history[1] else {
        panic!("not assistant")
    };
    let turn = rig_adapter::completed_turn(assistant.clone()).unwrap();
    assert_eq!(turn.calls.len(), 1);
    assert_eq!(
        rig_adapter::result_message(&turn.calls[0], "fn add(a: i32, b: i32) -> i32 { a - b }")
            .unwrap(),
        TOOL
    );
    let wire = OpenAIConfig::new("synthetic-dummy").chat("glm-5.3-flash");
    let tool = ToolDefinition::new(
        "read_fixture".try_into().unwrap(),
        "Read the single synthetic fixture",
        json!({"type":"object","properties":{"name":{"type":"string","enum":["synthetic.txt"]}},"required":["name"],"additionalProperties":false}),
    );
    let mut request = CompletionRequest::new(history[0].clone())
        .preamble(
            "Use the provided tool before answering. Only the named synthetic fixture exists.",
        )
        .tools(vec![tool]);
    request.chat_history.extend(history.into_iter().skip(1));
    request.max_tokens = Some(1024);
    let prepared = Completion::prepare(request, &wire.describe()).unwrap();
    let encoded = wire.encode(prepared, Mode::Unary).unwrap();
    let Body::Bytes(body) = encoded.request.body() else {
        panic!("not JSON")
    };
    let value: Value = serde_json::from_slice(body).unwrap();
    let messages = value["messages"].as_array().unwrap();
    let call = messages.iter().find(|m| m["role"] == "assistant").unwrap();
    let result = messages.iter().find(|m| m["role"] == "tool").unwrap();
    assert_eq!(call["tool_calls"][0]["id"], result["tool_call_id"]);
    assert_eq!(result["content"], "fn add(a: i32, b: i32) -> i32 { a - b }");
    assert_eq!(value["max_tokens"], 1024);
    println!("offline encoded chat: {}", value);
}
