//! An optional scope with an empty or blank text counts as not set, in each
//! tool. A client can fill each optional parameter with `""`.
//!
//! The test reads the tools and kinds from `GROUPS`, so a new tool is part of
//! it without a change here.

use std::path::Path;

use serde_json::{Value, json};

use super::fix_confirmation::{Client, body, project};
use crate::routes::{GROUPS, OPTIONAL_SCOPES};

/// The parameters that a kind needs. `fix_apply` and `similar_code` refuse
/// these values before they read a scope, so their rows prove only that the
/// server accepts the parameter. `validate_detailed` in the test fails
/// for a new kind that needs a row here.
fn required(tool: &str, kind: &str) -> Value {
    match (tool, kind) {
        ("inspect", "target") => json!({ "target": { "type": "file", "file": "src/lib.ts" } }),
        ("inspect", "file" | "impact-closure") => json!({ "file": "src/lib.ts" }),
        ("inspect", "query") => json!({ "queries": [{ "op": "graph.modules" }] }),
        ("inspect", "export") | ("trace", "symbol" | "symbol-chain" | "symbol-impact") => {
            json!({ "file": "src/lib.ts", "export_name": "used" })
        }
        ("trace", "import-path") => json!({ "from": "src/index.ts", "to": "src/lib.ts" }),
        ("trace", "dependency") => json!({ "package_name": "left-pad" }),
        ("trace", "clone") => json!({ "file": "src/lib.ts", "line": 1 }),
        ("trace", "error") => json!({ "trace": "at used (src/lib.ts:1:1)" }),
        ("guard", _) => json!({ "files": ["src/lib.ts"] }),
        ("fix_apply", _) => json!({ "plan": {} }),
        ("mutation", "plan") => json!({ "all": true }),
        ("mutation", "inspect") => json!({ "mutant_id": "m1" }),
        ("similar_code", "inspect") => json!({ "candidate_id": "sc_1", "snapshot": {} }),
        _ => json!({}),
    }
}

/// The error message of one call, or `None` for a report.
async fn error_of(client: &mut Client, id: u64, tool: &str, arguments: &Value) -> Option<String> {
    client
        .send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }))
        .await;
    let response = client.next(id).await;
    assert!(response["result"].is_object(), "{tool}: {response}");
    (response["result"]["isError"] == true).then(|| body(&response)["message"].to_string())
}

/// One tool and kind, its plain arguments, and the scopes that it accepts.
struct Case {
    tool: &'static str,
    plain: Value,
    scopes: Vec<&'static str>,
}

/// Each tool and kind that accepts a scope, without `coverage`. Its cloud
/// kinds use the network, and its local kinds start the server binary, which
/// is the test program here.
fn cases(root: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    for group in GROUPS.iter().filter(|group| group.name != "coverage") {
        let schema = group.schema();
        let kinds = schema["properties"][group.key]["enum"].as_array();
        let kinds: Vec<&str> = kinds.map_or_else(
            || vec![""],
            |list| list.iter().filter_map(Value::as_str).collect(),
        );
        for kind in kinds {
            let mut plain = required(group.name, kind);
            if !kind.is_empty() {
                plain[group.key] = json!(kind);
            }
            // The test needs its own `root`. The root scope tests cover a blank one.
            let scopes: Vec<&str> = OPTIONAL_SCOPES
                .into_iter()
                .filter(|scope| {
                    let mut call = plain.clone();
                    call[*scope] = json!("");
                    *scope != "root" && group.validate(call.as_object().unwrap()).is_ok()
                })
                .collect();
            if scopes.is_empty() {
                continue;
            }
            plain["root"] = json!(root);
            if let Err(error) = group.validate_detailed(plain.as_object().unwrap()) {
                panic!(
                    "{} {kind}: add a row to `required`: {}",
                    group.name, error.message
                );
            }
            cases.push(Case {
                tool: group.name,
                plain,
                scopes,
            });
        }
    }
    cases
}

#[tokio::test]
async fn a_blank_scope_gives_the_answer_of_the_call_without_it() {
    let (_dir, root) = project();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &["commit", "-q", "-m", "initial"],
    ] {
        fallow_engine::git_fixture::fixture_git(&root, args);
    }
    let mut client = Client::start();
    client.initialize(json!({})).await;
    let mut id = 1;
    let mut different = Vec::new();
    for Case {
        tool,
        plain,
        scopes,
    } in cases(&root)
    {
        id += 1;
        let expected = error_of(&mut client, id, tool, &plain).await;
        for blank in ["", " "] {
            let mut call = plain.clone();
            for scope in &scopes {
                call[*scope] = json!(blank);
            }
            id += 1;
            let actual = error_of(&mut client, id, tool, &call).await;
            if actual != expected {
                different.push(format!("{tool} {} {blank:?}: {actual:?}", plain["kind"]));
            }
        }
    }
    assert!(different.is_empty(), "{}", different.join("\n"));
}

#[tokio::test]
async fn a_needed_scope_and_an_unknown_scope_stay_refused() {
    let (_dir, root) = project();
    let root = root.to_string_lossy();
    let mut client = Client::start();
    client.initialize(json!({})).await;

    let gate = json!({ "root": root, "gate": "newly-reachable", "changed_since": "" });
    let message = error_of(&mut client, 2, "security", &gate).await.unwrap();
    assert!(message.contains("requires changed_since"), "{message}");

    let unknown = json!({ "root": root, "files": ["src/lib.ts"], "workspace": "" });
    let message = error_of(&mut client, 3, "guard", &unknown).await.unwrap();
    assert!(
        message.contains("Unknown parameter 'workspace'"),
        "{message}"
    );
}
