//! Compare complete reports on one checkout. Run with the addon built by
//! `npm --prefix crates/napi run build:debug` and
//! `FALLOW_SURFACE_NODE_ADDON="$PWD/crates/napi" cargo test -p fallow-mcp --test integration surface_differential::reports`.
//! Without the addon, the CLI and MCP checks still run.

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};

use super::project::{Checkout, Project, materialize};
use super::surfaces::{self, Mcp};

mod analyses;
mod audit;
mod baselines;
mod gates;
mod normalize;
mod similar;

fn env() -> surfaces::Env<'static> {
    static SIDECAR: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        format!("{dir}/../../tools/type-aware-sidecar/fallow-type-aware.mjs")
    });
    static VARS: std::sync::LazyLock<[(&str, &str); 3]> = std::sync::LazyLock::new(|| {
        [
            ("FALLOW_TYPE_AWARE_BIN", SIDECAR.as_str()),
            ("RAYON_NUM_THREADS", "2"),
            ("TOKIO_WORKER_THREADS", "2"),
        ]
    });
    &*VARS
}

fn fixture() -> Checkout {
    let mut project = Project::default();
    project.file("tsconfig.json", "{}");
    project.file(
        "package.json",
        r#"{"name":"reports","main":"src/index.ts"}"#,
    );
    project.file(
        "src/index.ts",
        "'use client'; import {compute} from './a'; console.log(compute(5));\n",
    );
    let mut body = String::from("export function compute(n: number) {\n");
    // Two 32-line files give an exact duplication percentage (62 of 64
    // lines) even when the hosts use different JSON number parsers.
    for i in 0..29 {
        writeln!(body, "  if (n === {i}) return {};", i + 1).unwrap();
    }
    body.push_str("  return 0;\n}\n");
    project.file("src/a.ts", body.clone());
    project.file("src/b.ts", body);
    project.file("src/tiny.ts", "export const tiny = 1;\n");
    let run = materialize(&project);
    fs::create_dir(run.root.join("node_modules")).unwrap();
    run
}

fn cli(root: &Path, args: &[&str]) -> Value {
    cli_with_binary(root, args, &crate::fallow_binary())
}

fn cli_with_binary(root: &Path, args: &[&str], binary: &Path) -> Value {
    let output = surfaces::command(binary, env())
        .current_dir(root)
        .args(args)
        .args(["--format", "json", "--quiet", "--root"])
        .arg(root)
        .output()
        .expect("run CLI");
    let code = output.status.code().expect("CLI exited");
    assert!(
        matches!(code, 0..=2 | 8),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("CLI report");
    assert_eq!(report["exit_code"], code, "{args:?}");
    normalize::report(report)
}

fn mcp(root: &Path, tool: &str, params: Value) -> Value {
    mcp_with_binary(root, tool, params, &crate::fallow_binary())
}

fn mcp_with_binary(root: &Path, tool: &str, params: Value, binary: &Path) -> Value {
    // A CLI fallback can return the same JSON. Record each invocation.
    let dir = tempfile::tempdir().unwrap();
    let wrapper = dir.path().join("fallow");
    let log = dir.path().join("calls");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
printf '%s\n' "$1" >> "$REPORT_LOG"
exec "$REPORT_CLI" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = env().to_vec();
    env.extend([
        ("REPORT_LOG", log.to_str().unwrap()),
        ("REPORT_CLI", binary.to_str().unwrap()),
    ]);
    let executable = Path::new(env!("CARGO_BIN_EXE_fallow-mcp"));
    let sibling = binary.with_file_name("fallow-mcp");
    let mut server = if tool == "similar_code" && params["kind"] == "find" {
        if fs::hard_link(executable, &sibling).is_err() {
            fs::copy(executable, &sibling).unwrap();
        }
        Mcp::start_executable(root, &env, &wrapper, &sibling)
    } else {
        Mcp::start_with_binary(root, &env, &wrapper)
    };
    let (error, report) = server.call_report(tool, root, params);
    assert_eq!(
        error,
        matches!(report["exit_code"].as_i64(), Some(2 | 8)),
        "{tool}: {report}"
    );
    assert!(!log.exists(), "{tool} ran the CLI");
    report
}

fn node_export<'a>(tool: &'a str, params: &Value) -> Option<&'a str> {
    match tool {
        "analyze" | "audit" | "guard" | "security" => Some(tool),
        "inspect" if params["kind"] == "target" => Some("inspect"),
        "inspect" if params["kind"] == "impact-closure" => Some("impactClosure"),
        "project" if params["kind"] == "info" => Some("project"),
        _ => None,
    }
}

fn compare(checkout: &Checkout, args: &[&str], tool: &str, params: Value) -> Value {
    let root = &checkout.root;
    let reference = cli(root, args);
    if let (Some(export), Some(addon)) = (node_export(tool, &params), surfaces::node_addon()) {
        let mut options = json!({"root":root});
        if args.contains(&"--explain") {
            options["explain"] = json!(true);
        }
        for (field, value) in params.as_object().unwrap() {
            match field.as_str() {
                "type_aware" => options["typeAware"] = json!({"enabled":value}),
                "kind" if tool == "audit" => options["view"] = value.clone(),
                "include_fragments" => (),
                "kind" if matches!(tool, "inspect" | "project") => (),
                "target" if tool == "inspect" && value["type"] == "symbol" => {
                    options["target"] = json!({"type":"symbol","file":value["file"],"exportName":value["export_name"]});
                }
                _ => {
                    let mut parts = field.split('_');
                    let mut key = parts.next().unwrap().to_string();
                    for part in parts {
                        key.push_str(&part[..1].to_uppercase());
                        key.push_str(&part[1..]);
                    }
                    options[key] = value.clone();
                }
            }
        }
        let actual = surfaces::node(&addon, export, &options, root, env());
        normalize::equal_js(export, &reference, &normalize::report(actual));
    }
    let actual = mcp(root, tool, params);
    assert_eq!(reference, normalize::report(actual), "{tool} {args:?}");
    reference
}
