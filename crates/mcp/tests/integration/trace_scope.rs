//! Focused traces follow the project graph. Only an inspection report can
//! narrow its analysis evidence to one workspace.

#![allow(clippy::expect_used, reason = "fixture setup failures stop the test")]

use crate::cloud_runtime_context::tool_payload;
use crate::typed_route_env_coverage::McpServer;
use serde_json::json;
use std::fs;

const FILE: &str = "packages/a/shared.ts";
const TEST: &str = "packages/b/only.test.ts";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    for package in ["a", "b"] {
        let path = root.join("packages").join(package);
        fs::create_dir_all(&path).expect("workspace");
        let manifest = json!({"name":package,"main":"index.ts"});
        fs::write(path.join("package.json"), manifest.to_string()).expect("package");
    }
    let manifest =
        json!({"private":true,"workspaces":["packages/*"],"devDependencies":{"vitest":"1.0.0"}});
    fs::write(root.join("package.json"), manifest.to_string()).expect("root package");
    for (path, code) in [
        (FILE, "export const only = 1;"),
        ("packages/a/unused.ts", "export const unused = 1;"),
        ("packages/b/unused.ts", "export const unused = 2;"),
        ("packages/a/index.ts", "import './shared';"),
        ("packages/b/index.ts", "export const main = 1;"),
        ("packages/b/start.ts", "import './only.test';"),
        (
            TEST,
            "import { only } from '../a/shared'; import { foo } from 'lib'; export function check() { return foo(only); }",
        ),
    ] {
        fs::write(root.join(path), code).expect("source");
    }
    dir
}

#[test]
fn symbol_chain_bounds_resolved_hops_and_selects_directions() {
    let dir = project();
    fs::write(
        dir.path().join(FILE),
        "import { unused } from './unused'; import { main } from '../b/index'; export const only = main + unused;",
    ).expect("imports");
    let mut server = McpServer::start_with_env(&[]);
    let mut args = json!({
        "kind":"symbol-chain", "root":dir.path(), "file":FILE, "export_name":"only",
        "callees":true, "depth":1, "limit":1
    });
    let result = tool_payload(&server.call_raw("trace", &args));
    assert_eq!(result["depth"], 1, "{result}");
    assert_eq!(result["callees"][0]["local_name"], "unused");
    assert_eq!(result["callees"].as_array().expect("hops").len(), 1);
    assert_eq!(result["callees_omitted"], 1);
    assert!(result.get("callers").is_none());

    args["callers"] = json!(true);
    args["callees"] = json!(false);
    let result = tool_payload(&server.call_raw("trace", &args));
    assert_eq!(result["callers"][0]["file"], TEST);
    assert!(result.get("callees").is_none());
    assert!(result.get("callees_omitted").is_none());

    args.as_object_mut().expect("arguments").remove("callers");
    assert_eq!(tool_payload(&server.call_raw("trace", &args)), result);
    args["callers"] = json!(false);
    let response = server.call_raw("trace", &args);
    assert_eq!(response["isError"], true);
    assert_eq!(tool_payload(&response)["code"], "FALLOW_INVALID_INPUT");

    args.as_object_mut().expect("arguments").remove("callees");
    let result = tool_payload(&server.call_raw("trace", &args));
    assert!(result.get("callers").is_none());
    assert_eq!(result["callees_omitted"], 1);
    args["max_output_bytes"] = json!(100);
    let refusal = tool_payload(&server.call_raw("trace", &args));
    assert_eq!(refusal["code"], "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT");
    assert!(refusal["help"].as_str().expect("help").contains("omit it"));
    assert!(
        refusal["narrow"]
            .as_array()
            .expect("parameters")
            .contains(&json!("limit"))
    );
}

#[test]
fn explicit_production_controls_test_imports_in_both_directions() {
    let dir = project();
    let root = dir.path();
    let cases = [
        (
            "inspect",
            json!({"kind":"export","file":FILE,"export_name":"only"}),
            "/is_used",
            json!(true),
            json!(false),
        ),
        (
            "inspect",
            json!({"kind":"file","file":FILE}),
            "/exports/0/reference_count",
            json!(1),
            json!(0),
        ),
        (
            "trace",
            json!({"kind":"import-path","from":"packages/b/start.ts","to":FILE}),
            "/reachable",
            json!(true),
            json!(false),
        ),
        (
            "trace",
            json!({"kind":"error","trace":format!("Error: boom\n    at check ({TEST}:1:88)")}),
            "/frames/0/origin",
            json!("in_project"),
            json!("out_of_corpus"),
        ),
        (
            "trace",
            json!({"kind":"dependency","package_name":"lib"}),
            "/imported_by",
            json!([TEST]),
            json!([]),
        ),
    ];
    for configured in [false, true] {
        if configured {
            fs::write(root.join(".fallowrc.json"), r#"{"production":true}"#).expect("config");
        }
        let mut server = McpServer::start_with_env(&[]);
        for (tool, args, pointer, dev, prod) in &cases {
            for setting in [None, Some(!configured)] {
                let mut call = args.clone();
                call["root"] = json!(root);
                if let Some(value) = setting {
                    call["production"] = json!(value);
                }
                let report = tool_payload(&server.call_raw(tool, &call));
                let expected = if setting.unwrap_or(configured) {
                    prod
                } else {
                    dev
                };
                assert_eq!(report.pointer(pointer), Some(expected), "{call}: {report}");
            }
        }
    }
}

#[test]
fn only_target_scopes_inspection_evidence() {
    let dir = project();
    let mut server = McpServer::start_with_env(&[]);
    for target in [
        json!({"type":"file","file":FILE}),
        json!({"type":"symbol","file":FILE,"export_name":"only"}),
    ] {
        let mut args = json!({"kind":"target","target":target,"root":dir.path()});
        for (workspace, count) in [(None, 7), (Some("a"), 3), (Some("b"), 4)] {
            if let Some(name) = workspace {
                args["workspace"] = json!(name);
            }
            let report = tool_payload(&server.call_raw("inspect", &args));
            assert_eq!(
                report["evidence"]["complexity"]["data"]["summary"]["files_analyzed"], count,
                "{args}: {report}"
            );
        }
    }
}

#[test]
fn direct_and_code_mode_calls_reject_workspace_on_project_wide_traces() {
    let dir = project();
    let mut server = McpServer::start_with_env(&[]);
    for (tool, mut args) in [
        ("inspect", json!({"kind":"file","file":FILE})),
        (
            "inspect",
            json!({"kind":"export","file":FILE,"export_name":"only"}),
        ),
        ("inspect", json!({"kind":"impact-closure","file":FILE})),
        ("trace", json!({"kind":"import-path","from":TEST,"to":FILE})),
        ("trace", json!({"kind":"error","trace":"Error: boom"})),
        ("trace", json!({"kind":"dependency","package_name":"lib"})),
        (
            "trace",
            json!({"kind":"dependency","package_name":"lib","foo":1}),
        ),
        ("trace", json!({"kind":"clone","file":FILE,"line":1})),
    ] {
        args["workspace"] = json!("a");
        let mut direct = args.clone();
        direct["root"] = json!(dir.path());
        let reply = server.call_raw(tool, &direct);
        let error = tool_payload(&reply);
        assert_eq!(reply["isError"], true, "{direct}: {error}");
        assert_eq!(error["code"], "FALLOW_MCP_INVALID_ARGUMENT");
        let message = if tool == "inspect" {
            "Parameter 'workspace' requires kind = target."
        } else {
            "No trace kind accepts 'workspace'. Remove 'workspace' to trace across the project."
        };
        assert_eq!(error["message"], message);
        let code = format!("return fallow.{tool}({args});");
        let envelope =
            tool_payload(&server.call_raw("code_execute", &json!({"root":dir.path(),"code":code})));
        assert_eq!(envelope["ok"], false, "{code}: {envelope}");
        assert_eq!(envelope["error"], format!("invalid tool params: {message}"));
    }
}

#[test]
fn inspect_export_names_the_unread_consumer() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"shop","main":"index.ts"}"#,
    )?;
    fs::write(
        dir.path().join("index.ts"),
        "import './consumer'; import './a';",
    )?;
    fs::write(dir.path().join("a.ts"), "export const price = 1;")?;
    fs::write(
        dir.path().join("consumer.ts"),
        "import { price } from './a'; console.log(price); const broken = ;",
    )?;
    let mut server = McpServer::start_with_env(&[]);
    let args = json!({"root":dir.path(),"kind":"export","file":"a.ts","export_name":"price"});
    let result = tool_payload(&server.call_raw("inspect", &args));
    assert_eq!(
        result["reachability_caveats"],
        json!(["incomplete-import-graph"]),
        "{result}"
    );
    assert_eq!(result["unread_sources"], json!(["consumer.ts"]));
    Ok(())
}
