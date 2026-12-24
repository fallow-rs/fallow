//! The server refuses a tool call whose `root` is outside the roots of the
//! client, or outside its own directory when the client declares no root,
//! and a save path that names an existing file that fallow did not save.
//!
//! The tests speak raw JSON-RPC, so the server sends a real `roots/list`
//! request, and they run the real `fallow` binary.

use std::path::Path;

use serde_json::{Value, json};

use super::e2e::fallow_binary;
use super::fix_confirmation::{Client, body, library, project};
use crate::root_scope::{
    ROOT_OUTSIDE_SCOPE_CODE, ROOTS_INPUT_KEY, ROOTS_UNAVAILABLE_CODE, is_saved_by_fallow,
};

const UNUSED_EXPORT: &str = "export const unusedHelper";

fn call(id: u64, tool: &str, arguments: Value) -> Value {
    let mut message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": tool }
    });
    message["params"]["arguments"] = arguments;
    message
}

fn fix_apply(id: u64, root: &Path) -> Value {
    call(id, "fix_apply", super::fix_confirmation::arguments(root))
}

fn file_uri(path: &Path) -> String {
    url::Url::from_directory_path(path.canonicalize().expect("canonical root"))
        .expect("a file URI")
        .to_string()
}

/// Answer the `roots/list` request of the server with `roots`, then return
/// the response with `id`.
async fn answer_roots(client: &mut Client, id: u64, roots: &[&Path]) -> Value {
    let request = client.next(id).await;
    assert_eq!(request["method"], "roots/list", "{request}");
    let roots: Vec<Value> = roots
        .iter()
        .map(|root| json!({ "uri": file_uri(root) }))
        .collect();
    client
        .send(json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "roots": roots } }))
        .await;
    client.next(id).await
}

fn assert_refused(response: &Value, code: &str) {
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_eq!(body(response)["code"], code, "{response}");
}

#[tokio::test]
async fn fix_apply_outside_the_client_roots_writes_nothing() {
    let (_allowed_dir, allowed) = project();
    let (_other_dir, other) = project();
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;

    client.send(fix_apply(2, &other)).await;
    let response = answer_roots(&mut client, 2, &[&allowed]).await;
    assert_refused(&response, ROOT_OUTSIDE_SCOPE_CODE);
    assert!(library(&other).contains(UNUSED_EXPORT), "fix_apply wrote");

    // The server caches the roots, so the next call needs no new request.
    client.send(fix_apply(3, &allowed)).await;
    let response = client.next(3).await;
    assert_ne!(response["result"]["isError"], true, "{response}");
    assert_eq!(body(&response)["total_fixed"], 1, "{response}");
    assert!(!library(&allowed).contains(UNUSED_EXPORT));
}

#[tokio::test]
async fn a_changed_root_list_is_read_again() {
    let (_first_dir, first) = project();
    let (_second_dir, second) = project();
    let mut client = Client::start_confined();
    client
        .initialize(json!({ "roots": { "listChanged": true } }))
        .await;

    client.send(fix_apply(2, &second)).await;
    let response = answer_roots(&mut client, 2, &[&first]).await;
    assert_refused(&response, ROOT_OUTSIDE_SCOPE_CODE);

    client
        .send(json!({ "jsonrpc": "2.0", "method": "notifications/roots/list_changed" }))
        .await;
    client.send(fix_apply(3, &second)).await;
    let response = answer_roots(&mut client, 3, &[&second]).await;
    assert_eq!(body(&response)["total_fixed"], 1, "{response}");
}

#[tokio::test]
async fn without_client_roots_a_root_outside_the_server_directory_is_refused() {
    let (_dir, root) = project();
    let mut client = Client::start_confined();
    client.initialize(json!({})).await;
    client.send(fix_apply(2, &root)).await;
    let response = client.next(2).await;
    assert_refused(&response, ROOT_OUTSIDE_SCOPE_CODE);
    let message = body(&response)["message"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(message.contains("outside"), "{message}");
    assert!(library(&root).contains(UNUSED_EXPORT), "fix_apply wrote");
}

#[tokio::test]
async fn a_save_baseline_over_a_source_file_is_refused() {
    let (_dir, root) = project();
    let target = root.join("src/lib.ts");
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;
    client
        .send(call(
            2,
            "analyze",
            json!({
                "root": root.to_string_lossy(),
                "save_baseline": target.to_string_lossy(),
                "no_cache": true,
            }),
        ))
        .await;
    let response = client.next(2).await;
    assert_refused(&response, "FALLOW_MCP_INVALID_ARGUMENT");
    assert!(
        library(&root).contains(UNUSED_EXPORT),
        "the baseline replaced the source"
    );
}

#[tokio::test]
async fn a_call_without_a_root_outside_the_client_roots_is_refused() {
    let (_dir, allowed) = project();
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;
    // The server directory (the crate folder) is not a client root.
    client
        .send(call(
            2,
            "project",
            json!({ "root": null, "no_cache": true }),
        ))
        .await;
    let response = answer_roots(&mut client, 2, &[&allowed]).await;
    assert_refused(&response, ROOT_OUTSIDE_SCOPE_CODE);
    client
        .send(call(3, "project", json!({ "no_cache": true })))
        .await;
    assert_refused(&client.next(3).await, ROOT_OUTSIDE_SCOPE_CODE);
    // A blank root is the same directory, not a folder with a blank name.
    for (id, blank) in [(4, ""), (5, " ")] {
        let arguments = json!({ "root": blank, "no_cache": true });
        client.send(call(id, "project", arguments)).await;
        assert_eq!(body(&client.next(id).await), body(&response), "{blank:?}");
    }
}

#[tokio::test]
async fn a_failed_roots_request_refuses_the_call() {
    let (_dir, root) = project();
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;
    client.send(fix_apply(2, &root)).await;
    let request = client.next(2).await;
    assert_eq!(request["method"], "roots/list", "{request}");
    client
        .send(json!({
            "jsonrpc": "2.0",
            "id": request["id"],
            "error": { "code": -32603, "message": "no workspace" }
        }))
        .await;
    assert_refused(&client.next(2).await, ROOTS_UNAVAILABLE_CODE);
    assert!(library(&root).contains(UNUSED_EXPORT), "fix_apply wrote");
}

/// A `tools/call` on protocol 2026-07-28: no initialize, inline metadata.
fn inline_call(id: u64, tool: &str, arguments: Value, roots_answer: Option<&[&Path]>) -> Value {
    let mut params = json!({
        "name": tool,
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": { "roots": {} },
            "io.modelcontextprotocol/clientInfo": { "name": "root-scope-test", "version": "0" }
        }
    });
    params["arguments"] = arguments;
    if let Some(roots) = roots_answer {
        let roots: Vec<Value> = roots
            .iter()
            .map(|root| json!({ "uri": file_uri(root) }))
            .collect();
        params["inputResponses"] = json!({ ROOTS_INPUT_KEY: { "roots": roots } });
    }
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params })
}

#[tokio::test]
async fn the_2026_protocol_asks_for_the_roots_in_the_result() {
    let (_allowed_dir, allowed) = project();
    let (_other_dir, other) = project();
    let mut client = Client::start_confined();
    let arguments = json!({ "root": other.to_string_lossy(), "no_cache": true });

    client
        .send(inline_call(2, "project", arguments.clone(), None))
        .await;
    let response = client.next(2).await;
    let result = &response["result"];
    assert_eq!(result["resultType"], "input_required", "{response}");
    assert_eq!(
        result["inputRequests"][ROOTS_INPUT_KEY]["method"], "roots/list",
        "{response}"
    );

    client
        .send(inline_call(3, "project", arguments, Some(&[&allowed])))
        .await;
    assert_refused(&client.next(3).await, ROOT_OUTSIDE_SCOPE_CODE);

    // The answer stays cached, so the next call runs without a new round.
    let arguments = json!({ "root": allowed.to_string_lossy(), "no_cache": true });
    client
        .send(inline_call(4, "project", arguments, None))
        .await;
    let response = client.next(4).await;
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert!(body(&response)["file_count"].is_number(), "{response}");
}

#[tokio::test]
async fn a_tool_without_a_root_needs_no_roots() {
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;
    client
        .send(call(2, "explain", json!({ "rule": "unused-export" })))
        .await;
    let response = client.next(2).await;
    assert!(
        response.get("method").is_none(),
        "no roots request: {response}"
    );
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], false, "{response}");
}

/// Each file that the CLI saves is a valid save target for the next save.
#[test]
fn every_file_that_the_cli_saves_is_recognised() {
    let (_dir, root) = project();
    let save = |args: &[&str]| {
        let status = std::process::Command::new(fallow_binary())
            .current_dir(&root)
            .args(args)
            .args(["--quiet", "--no-cache"])
            .env("FALLOW_TELEMETRY_DISABLED", "1")
            .output()
            .expect("run fallow");
        assert!(
            status.status.code().is_some_and(|code| code < 2),
            "{args:?}: {status:?}"
        );
    };
    save(&["dead-code", "--save-baseline", "dead.json"]);
    save(&["duplication", "--save-baseline", "duplication.json"]);
    save(&[
        "health",
        "--save-baseline",
        "health.json",
        "--save-snapshot",
        "snapshot.json",
    ]);
    save(&["dead-code", "--save-regression-baseline", "regression.json"]);
    for file in [
        "dead.json",
        "duplication.json",
        "health.json",
        "snapshot.json",
        "regression.json",
    ] {
        let content = std::fs::read_to_string(root.join(file)).expect("a saved file");
        assert!(is_saved_by_fallow(&content), "{file}: {content}");
    }
    assert!(!is_saved_by_fallow(
        &std::fs::read_to_string(root.join("package.json")).unwrap()
    ));
}

/// A config with a private field name and value, outside of every project.
fn config_outside_the_project() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("credentials.json");
    std::fs::write(&config, "{\n  \"dbPassword\": \"hunter2\"\n}").expect("config");
    let config = config.to_string_lossy().into_owned();
    (dir, config)
}

fn assert_hides_the_file(response: &Value) {
    let text = response.to_string();
    assert!(text.contains("credentials.json"), "{text}");
    assert!(!text.contains("dbPassword"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
}

#[tokio::test]
async fn the_error_of_a_config_outside_the_project_hides_its_text() {
    let (_dir, root) = project();
    let (_config_dir, config) = config_outside_the_project();
    let mut client = Client::start_confined();
    client.initialize(json!({ "roots": {} })).await;
    client
        .send(call(
            2,
            "analyze",
            json!({ "root": root, "config": config }),
        ))
        .await;
    let response = answer_roots(&mut client, 2, &[&root]).await;
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert_eq!(body(&response)["code"], "FALLOW_CONFIG_LOAD_FAILED");
    assert_hides_the_file(&response);

    for (id, tool, kind) in [
        (3, "analyze", Some("health")),
        (4, "analyze", Some("duplication")),
        (5, "audit", None),
        (6, "project", None),
    ] {
        let mut arguments = json!({ "root": root, "config": config });
        if let Some(kind) = kind {
            arguments["kind"] = kind.into();
        }
        client.send(call(id, tool, arguments)).await;
        let response = client.next(id).await;
        assert_eq!(response["result"]["isError"], true, "{tool}: {response}");
        assert_hides_the_file(&response);
    }
}
