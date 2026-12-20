use super::super::FallowMcp;

#[test]
fn tools_list_fits_the_discovery_budget() {
    let tools = FallowMcp::new().tool_router.list_all();
    for tool in &tools {
        let description = tool.description.as_deref().unwrap();
        assert!(
            !description.is_empty() && description.chars().count() <= 250,
            "{}",
            tool.name
        );
    }
    let response = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"tools":tools}});
    let bytes = serde_json::to_vec(&response).unwrap().len();
    assert!(bytes < 24_000, "tools/list uses {bytes} bytes");
}
