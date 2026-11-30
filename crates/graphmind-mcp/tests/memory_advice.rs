//! The memory advice the MCP server gives agents: update a changed fact instead of adding a
//! contradicting one, and keep priority for the few facts every session needs.

use graphmind_mcp::server::{tool_defs, GraphmindServer};
use rmcp::ServerHandler;
use serde_json::Value;

/// The `priority` description of a tool's input schema, found with `at`.
fn priority_description(tool: &str, at: impl Fn(&Value) -> &Value) -> String {
    let def = tool_defs()
        .into_iter()
        .find(|t| t.name == tool)
        .unwrap_or_else(|| panic!("{tool} is defined"));
    let schema = Value::Object((*def.input_schema).clone());
    at(&schema)["description"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool}'s priority has a description"))
        .to_string()
}

#[test]
fn every_priority_advice_is_for_few_facts_and_instructions_offer_updates() {
    let instructions = GraphmindServer.get_info().instructions.expect("the server sends instructions");
    let surfaces = [
        ("instructions", instructions.clone()),
        ("gm_memory_add", priority_description("gm_memory_add", |s| &s["properties"]["priority"])),
        (
            "gm_session_analyze",
            priority_description("gm_session_analyze", |s| &s["properties"]["facts"]["items"]["properties"]["priority"]),
        ),
    ];
    for (name, text) in &surfaces {
        assert!(text.contains("few"), "{name} keeps priority for a few facts: {text}");
    }
    assert!(instructions.contains("gm_memory_update"), "{instructions}");
}
