//! End-to-end tests that run the tools on real projects and parse the report.
//!
//! Some tests require the `fallow` binary in the Cargo profile directory of the
//! test binary (for example `target/debug/fallow`). When running
//! `cargo test --workspace`, Cargo builds it automatically. If running `cargo test -p fallow-mcp`
//! alone, build the binary first: `cargo build -p fallow-cli`.

use std::path::{Path, PathBuf};

use rmcp::model::ContentBlock;

use crate::tools::{
    execute_code_mode, inspect_target, run_analyze, run_find_duplication, run_fix_apply,
    run_fix_preview, run_impact_closure, run_project_info, run_security_candidates,
    run_trace_clone_tool, run_trace_dependency_tool, run_trace_error_tool, run_trace_export_tool,
    run_trace_file_tool,
};

/// The Cargo profile directory of the running test binary. Older Cargo
/// puts test binaries in `<target>/<profile>/deps`. Newer Cargo puts them in
/// `<target>/<profile>/build/<pkg>/<hash>/out`. The `fallow` binary is in
/// `<target>/<profile>` for both, so this follows `CARGO_TARGET_DIR` and
/// `build.target-dir`.
pub(super) fn cargo_profile_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let dir = exe.parent().expect("test binary directory");
    dir.ancestors()
        .find(|ancestor| ancestor.ends_with("deps") || ancestor.ends_with("build"))
        .and_then(Path::parent)
        .unwrap_or(dir)
        .to_path_buf()
}

/// Resolve the fallow binary from `FALLOW_BIN`, or the Cargo profile directory.
pub(super) fn fallow_binary() -> String {
    if let Ok(bin) = std::env::var("FALLOW_BIN") {
        return bin;
    }
    let mut path = cargo_profile_dir().join("fallow");
    if cfg!(windows) {
        path.set_extension("exe");
    }
    assert!(
        path.is_file(),
        "fallow binary not found at {path:?}. Build it first: cargo build -p fallow-cli"
    );
    path.to_string_lossy().to_string()
}

/// Resolve a fixture path relative to the workspace root.
fn fixture_path(name: &str) -> PathBuf {
    let mut path = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    path.pop();
    path.pop();
    path.push("tests/fixtures");
    path.push(name);
    path
}

/// Extract the text content from a `CallToolResult`.
fn extract_text(result: &rmcp::model::CallToolResult) -> &str {
    match &result.content[0] {
        ContentBlock::Text(t) => &t.text,
        _ => panic!("expected text content"),
    }
}

#[tokio::test]
async fn e2e_analyze_returns_json_on_basic_project() {
    let root = fixture_path("basic-project");
    let params = crate::params::AnalyzeParams {
        root: Some(root.to_string_lossy().to_string()),
        ..Default::default()
    };
    let result = run_analyze(params).await.unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert!(
        json.get("schema_version").is_some(),
        "analyze output should have schema_version"
    );
    assert!(
        json.get("total_findings").is_some(),
        "analyze output should have total_findings"
    );
}

#[tokio::test]
async fn e2e_project_info_returns_files() {
    let root = fixture_path("basic-project");
    let params = crate::params::ProjectInfoParams {
        root: Some(root.to_string_lossy().to_string()),
        ..Default::default()
    };
    let result = run_project_info(params).await.unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    let file_count = json["file_count"].as_u64().unwrap_or(0);
    assert!(
        file_count > 0,
        "project_info should report files, got file_count={file_count}"
    );
}

#[test]
fn e2e_code_execute_runs_project_info_on_basic_project() {
    let bin = fallow_binary();
    let root = fixture_path("basic-project");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: "return { fileCount: fallow.project({ sections: ['files'] }).file_count, root };"
                .to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(10_000),
            max_output_bytes: Some(1_000_000),
        },
        None,
    )
    .unwrap_or_else(|err| panic!("code mode should succeed: {err}"));

    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(true));
    assert!(json["result"]["fileCount"].as_u64().unwrap_or(0) > 0);
    assert_eq!(json["calls"][0]["tool"].as_str(), Some("project"));
}

#[test]
fn code_execute_examples_return_unused_export_names() {
    let tools = super::super::FallowMcp::new().tool_router.list_all();
    let tool = tools.iter().find(|t| t.name == "code_execute").unwrap();
    let guide = crate::tool_guides::tool_guide("code_execute").unwrap();
    let root = fixture_path("basic-project");
    for text in [
        tool.description.as_deref().unwrap(),
        guide.sections[0].detail,
    ] {
        let code = text
            .split('`')
            .find(|part| part.contains("=>"))
            .expect("JavaScript example");
        let output = execute_code_mode(
            fallow_binary(),
            crate::params::CodeExecuteParams {
                code: code.to_owned(),
                root: Some(root.to_string_lossy().into_owned()),
                timeout_ms: None,
                max_output_bytes: None,
            },
            None,
        )
        .expect("the published example must run");
        let json: serde_json::Value = serde_json::from_str(&output).unwrap();
        let names = json["result"].as_array().expect("export names");
        assert!(
            names.iter().any(|name| name == "unusedFunction"),
            "{output}"
        );
        assert!(!names.iter().any(|name| name == "usedFunction"), "{output}");
    }
}

/// A real fan-out over the real binary: one in-process element and two
/// subprocess-backed ones, positionally aligned, with the repeat served from
/// the snippet's memo instead of a third analysis.
///
/// The subprocess elements are deliberately git-independent. `audit` resolves
/// a base branch, which a detached shallow CI checkout cannot detect, so it
/// exits 2 there and would fail this element on CI while passing locally.
#[test]
fn e2e_code_execute_batches_real_analyses_and_reuses_the_memo() {
    let bin = fallow_binary();
    let root = fixture_path("basic-project");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: r#"
            const batch = fallow.all([
                { tool: "project", params: { sections: ['files'] } },
                { tool: "analyze", params: { kind: "dead-code", only_rules: ["unused-export"] } },
                { tool: "analyze", params: { kind: "duplication" } },
                { tool: "project", params: { sections: ['files'] } }
            ]);
            return {
                ok: batch.map((element) => element.ok),
                fileCount: batch[0].value.file_count,
                deadCodeKind: batch[1].value.kind,
                duplicationKind: batch[2].value.kind,
                repeated: batch[3].value.file_count
            };
            "#
            .to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(30_000),
            max_output_bytes: Some(4_000_000),
        },
        None,
    )
    .unwrap_or_else(|err| panic!("batched code mode should succeed: {err}"));

    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(true));
    assert_eq!(
        json["result"]["ok"],
        serde_json::json!([true, true, true, true])
    );
    assert!(json["result"]["fileCount"].as_u64().unwrap_or(0) > 0);
    assert_eq!(json["result"]["deadCodeKind"], "dead-code");
    assert_eq!(json["result"]["duplicationKind"], "duplication");
    assert_eq!(json["result"]["repeated"], json["result"]["fileCount"]);

    let calls = json["calls"].as_array().expect("calls");
    assert_eq!(calls.len(), 4, "every element stays in the trace: {output}");
    assert_eq!(calls[3]["cache_hit"], true);
    assert_eq!(
        calls[3]["output_bytes"], calls[0]["output_bytes"],
        "repeated element must report cached output_bytes: {output}"
    );
    assert!(calls[3]["output_bytes"].as_u64().unwrap_or(0) > 0);
    assert!(calls[0].get("cache_hit").is_none());
}

#[test]
fn e2e_code_execute_joins_batched_graph_queries_with_dead_code() {
    let bin = fallow_binary();
    let root = fixture_path("basic-project");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: r#"
            const [query, dc, badItem] = fallow.all([
                {
                    tool: "inspect",
                    params: {
                        kind: "query",
                        queries: [
                            { op: "graph.modules", params: { reachable: true } },
                            { op: "facts.exports", params: { includeReExports: true } },
                            { op: "facts.imports", params: {} },
                            { op: "graph.affectedWorkspaces", params: { files: ["src/missing.ts"] } }
                        ]
                    }
                },
                {
                    tool: "analyze",
                    params: { kind: "dead-code", only_rules: ["unused-export"] }
                },
                {
                    tool: "inspect",
                    params: {
                        kind: "query",
                        queries: [{ op: "graph.modules", filter: { minFanIn: 1 } }]
                    }
                }
            ]);
            const modules = query.value.results[0].data;
            const exports = query.value.results[1].data;
            const affectedWs = query.value.results[3].data;
            const unused = new Set(dc.value.findings.map((f) => f.details.export_name));
            return {
                kind: query.value.kind,
                protocolVersion: query.value.protocol_version,
                schemaVersion: query.value.schema_version,
                moduleCount: modules.length,
                hasFanIn: modules.every((m) => typeof m.fanIn === "number"),
                exportCount: exports.length,
                unresolvedSeed: affectedWs.unresolved,
                rejectedUnknownItemKey: !badItem.ok,
                unusedMatchingExports: exports
                    .filter((e) => unused.has(e.name))
                    .map((e) => e.name)
            };
            "#
            .to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(30_000),
            max_output_bytes: Some(4_000_000),
        },
        None,
    )
    .unwrap_or_else(|err| panic!("code mode graph query join should succeed: {err}"));

    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(true), "{output}");
    assert_eq!(json["result"]["kind"], "graph-query", "{output}");
    assert_eq!(json["result"]["protocolVersion"], 1, "{output}");
    assert_eq!(json["result"]["schemaVersion"], 1, "{output}");
    assert!(
        json["result"]["moduleCount"].as_u64().unwrap_or(0) > 0,
        "{output}"
    );
    assert_eq!(json["result"]["hasFanIn"], true, "{output}");
    assert_eq!(
        json["result"]["unresolvedSeed"],
        serde_json::json!(["src/missing.ts"]),
        "{output}"
    );
    assert_eq!(json["result"]["rejectedUnknownItemKey"], true, "{output}");
    assert!(
        json["result"]["exportCount"].as_u64().unwrap_or(0) > 0,
        "{output}"
    );
    let matched = json["result"]["unusedMatchingExports"].as_array().unwrap();
    assert!(
        matched.iter().any(|name| name == "unusedFunction"),
        "expected unusedFunction in joined result: {output}"
    );
}

#[test]
fn e2e_code_execute_enforces_host_output_limit() {
    let bin = fallow_binary();
    let root = fixture_path("basic-project");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: "return fallow.project({ sections: ['files'] });".to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(10_000),
            max_output_bytes: Some(1),
        },
        None,
    )
    .expect_err("code mode should cap host output");

    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(false));
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|error| error.contains("host output exceeded 1 bytes")),
        "output cap rejection should be explicit: {output}"
    );
}

#[test]
fn e2e_code_execute_rejects_fix_apply() {
    let bin = fallow_binary();
    let root = fixture_path("basic-project");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: "return fallow.run('fix_apply', {});".to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(1_000),
            max_output_bytes: Some(10_000),
        },
        None,
    )
    .expect_err("code mode should reject fix_apply");

    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(false));
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|error| error.contains("does not expose fix tools")),
        "fix_apply rejection should be explicit: {output}"
    );
    assert_eq!(json["calls"].as_array().map(Vec::len), Some(1));
    assert_eq!(json["calls"][0]["tool"].as_str(), Some("fix_apply"));
    assert_eq!(
        json["calls"][0]["error_kind"].as_str(),
        Some("unsupported_tool")
    );
}

#[tokio::test]
async fn e2e_analyze_with_one_rule() {
    let root = fixture_path("basic-project");
    let params = crate::params::AnalyzeParams {
        root: Some(root.to_string_lossy().to_string()),
        only_rules: Some(vec!["unused-file".to_string()]),
        ..Default::default()
    };
    let result = run_analyze(params).await.unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));

    let rows = json["findings"].as_array().expect("filtered findings");
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row["rule"] == "unused-file"));
}

#[tokio::test]
async fn e2e_security_candidates_returns_security_json() {
    let root = fixture_path("security-client-server-leak");
    let params = crate::params::SecurityCandidatesParams {
        root: Some(root.to_string_lossy().to_string()),
        ..Default::default()
    };
    let result = run_security_candidates(params).await.unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["kind"].as_str(), Some("security"));
    assert!(
        json["findings"].is_array(),
        "security output should include findings"
    );
}

#[tokio::test]
async fn e2e_security_candidates_paths_scope_the_report() {
    let root = fixture_path("security-client-server-leak");
    let params = crate::params::SecurityCandidatesParams {
        root: Some(root.to_string_lossy().to_string()),
        files: Some(vec!["src/export-browser.ts".to_string()]),
        ..Default::default()
    };
    let result = run_security_candidates(params).await.unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["kind"].as_str(), Some("security"));
    assert_eq!(
        json["findings"].as_array().map(Vec::len),
        Some(0),
        "unrelated path scope should filter the fixture candidate"
    );
}

#[tokio::test]
async fn api_backed_trace_export_tool_returns_json() {
    let root = fixture_path("basic-project");
    let result = run_trace_export_tool(crate::params::TraceExportParams {
        file: "src/utils.ts".to_string(),
        export_name: "usedFunction".to_string(),
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["file"].as_str(), Some("src/utils.ts"));
    assert_eq!(json["export_name"].as_str(), Some("usedFunction"));
    assert_eq!(json["namespace"].as_str(), Some("value"));
    assert_eq!(json["is_used"].as_bool(), Some(true));
}

#[tokio::test]
async fn api_backed_trace_error_tool_resolves_frames_against_the_graph() {
    let root = fixture_path("basic-project");
    let result = run_trace_error_tool(crate::params::TraceErrorParams {
        trace: "TypeError: value is not a function\n    at usedFunction (src/utils.ts:1:29)\n    at boot (node:internal/main/run_main_module:23:47)\n"
            .to_string(),
        source: None,
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["source"].as_str(), Some("mcp"));
    assert_eq!(json["frames"][0]["resolution"].as_str(), Some("resolved"));
    assert_eq!(
        json["frames"][0]["candidates"][0]["symbol"].as_str(),
        Some("usedFunction")
    );
    assert_eq!(
        json["frames"][1]["origin"].as_str(),
        Some("out_of_corpus"),
        "a runtime-internal frame keeps its row and is never asked about"
    );
    assert_eq!(json["counts"]["frames"].as_u64(), Some(2));
}

#[tokio::test]
async fn api_backed_trace_error_tool_refuses_an_empty_trace() {
    let root = fixture_path("basic-project");
    let result = run_trace_error_tool(crate::params::TraceErrorParams {
        trace: "   ".to_string(),
        source: None,
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(true));
    assert!(
        extract_text(&result).contains("trace"),
        "the refusal must name the field: {}",
        extract_text(&result)
    );
}

#[tokio::test]
async fn e2e_trace_file_returns_json() {
    let root = fixture_path("basic-project");
    let result = run_trace_file_tool(crate::params::TraceFileParams {
        file: "src/utils.ts".to_string(),
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["file"].as_str(), Some("src/utils.ts"));
    assert_eq!(json["is_reachable"].as_bool(), Some(true));
    assert!(
        json["exports"].is_array(),
        "trace_file should include exports"
    );
}

#[tokio::test]
async fn e2e_impact_closure_returns_json() {
    let root = fixture_path("basic-project");
    let result = run_impact_closure(crate::params::ImpactClosureParams {
        file: "src/utils.ts".to_string(),
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
        max_output_bytes: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["seed"].as_str(), Some("src/utils.ts"));
    assert!(json["affected_not_shown"].is_array());
    assert!(json["coordination_gap"].is_array());
}

#[tokio::test]
async fn e2e_inspect_target_file_returns_evidence_bundle() {
    let root = fixture_path("basic-project");
    let result = inspect_target(&crate::params::InspectTargetParams {
        target: crate::params::InspectTarget::File {
            file: "src/utils.ts".to_string(),
        },
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
        symbol_chain: None,
        include_churn: None,
        cloud: None,
        repo: None,
        format: None,
        max_output_bytes: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["kind"].as_str(), Some("inspect-target"));
    assert_eq!(json["target"]["type"].as_str(), Some("file"));
    assert_eq!(json["identity"]["file"].as_str(), Some("src/utils.ts"));
    assert_eq!(
        json["evidence"]["trace_file"]["status"].as_str(),
        Some("ok")
    );
    assert_eq!(json["evidence"]["dead_code"]["status"].as_str(), Some("ok"));
    assert!(json["evidence"]["trace_export"].is_null());
    assert!(json["evidence"].get("churn").is_none());
}

#[tokio::test]
async fn e2e_inspect_target_symbol_returns_symbol_and_file_evidence() {
    let root = fixture_path("basic-project");
    let result = inspect_target(&crate::params::InspectTargetParams {
        target: crate::params::InspectTarget::Symbol {
            file: "src/utils.ts".to_string(),
            export_name: "usedFunction".to_string(),
        },
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
        symbol_chain: None,
        include_churn: None,
        cloud: None,
        repo: None,
        format: None,
        max_output_bytes: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["kind"].as_str(), Some("inspect-target"));
    assert_eq!(json["target"]["type"].as_str(), Some("symbol"));
    assert_eq!(json["identity"]["file"].as_str(), Some("src/utils.ts"));
    assert_eq!(
        json["identity"]["export_name"].as_str(),
        Some("usedFunction")
    );
    assert_eq!(json["identity"]["is_used"].as_bool(), Some(true));
    assert_eq!(
        json["evidence"]["trace_export"]["status"].as_str(),
        Some("ok")
    );
    assert_eq!(
        json["evidence"]["duplication"]["scope"].as_str(),
        Some("project_filtered_to_file")
    );
    assert!(
        json["warnings"]
            .as_array()
            .is_some_and(|warnings| warnings.iter().any(|warning| warning
                .as_str()
                .is_some_and(|warning| warning.contains("file-scoped")))),
        "symbol bundles should make file-scoped evidence explicit"
    );
}

#[tokio::test]
async fn e2e_trace_dependency_returns_json() {
    let root = fixture_path("basic-project");
    let result = run_trace_dependency_tool(crate::params::TraceDependencyParams {
        package_name: "react".to_string(),
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        production: None,
        no_cache: None,
        threads: None,
        ..Default::default()
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["package_name"].as_str(), Some("react"));
    assert!(json["imported_by"].is_array());
}

/// Drop the run metadata, which changes on each run.
fn without_meta(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("_meta");
    }
    value
}

async fn trace_dependency_json(params: crate::params::TraceDependencyParams) -> serde_json::Value {
    let result = run_trace_dependency_tool(params).await.unwrap();
    assert_eq!(result.is_error, Some(false), "{}", extract_text(&result));
    let text = extract_text(&result);
    without_meta(
        serde_json::from_str(text)
            .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}")),
    )
}

#[tokio::test]
async fn e2e_trace_dependency_usage_fields_add_the_usage_object() {
    let root = fixture_path("trace-dependency-usage")
        .to_string_lossy()
        .to_string();
    let plain = trace_dependency_json(crate::params::TraceDependencyParams {
        package_name: "react-redux".to_string(),
        root: Some(root.clone()),
        no_cache: Some(true),
        ..Default::default()
    })
    .await;
    assert!(plain.get("usage").is_none(), "{plain:#}");

    let mut usage = trace_dependency_json(crate::params::TraceDependencyParams {
        package_name: "react-redux".to_string(),
        root: Some(root),
        no_cache: Some(true),
        specifiers: Some(vec!["useSelector".to_string()]),
        limit: Some(5),
        ..Default::default()
    })
    .await;
    assert_eq!(usage["usage"]["specifiers"][0]["name"], "useSelector");
    assert_eq!(usage["usage"]["sites"]["total"], 13);
    assert_eq!(
        usage["usage"]["sites"]["items"].as_array().map(Vec::len),
        Some(5)
    );
    usage.as_object_mut().unwrap().remove("usage");
    assert_eq!(usage, plain);
}

#[test]
fn e2e_code_execute_trace_dependency_accepts_usage_fields() {
    let bin = fallow_binary();
    let root = fixture_path("trace-dependency-usage");
    let output = execute_code_mode(
        bin,
        crate::params::CodeExecuteParams {
            code: r#"
            const plain = fallow.trace({ kind: "dependency", package_name: "react-redux", no_cache: true });
            const usage = fallow.trace({ kind: "dependency",
                package_name: "react-redux",
                no_cache: true,
                specifiers: ["useSelector"],
                sites: true
            });
            return {
                plainHasUsage: "usage" in plain,
                name: usage.usage.specifiers[0].name,
                total: usage.usage.sites.total
            };
            "#
            .to_string(),
            root: Some(root.to_string_lossy().to_string()),
            timeout_ms: Some(30_000),
            max_output_bytes: Some(1_000_000),
        },
        None,
    )
    .unwrap_or_else(|err| panic!("code mode should succeed: {err}"));
    let json: serde_json::Value = serde_json::from_str(&output)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {output}"));
    assert_eq!(json["ok"].as_bool(), Some(true), "{json:#}");
    assert_eq!(json["result"]["plainHasUsage"], false);
    assert_eq!(json["result"]["name"], "useSelector");
    assert_eq!(json["result"]["total"], 13);
}

#[tokio::test]
async fn api_backed_trace_clone_tool_returns_json() {
    let root = fixture_path("duplicate-code");
    let result = run_trace_clone_tool(crate::params::TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        line: Some(2),
        fingerprint: None,
        root: Some(root.to_string_lossy().to_string()),
        config: None,
        allow_remote_extends: None,
        mode: None,
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: None,
    })
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    assert_eq!(json["file"].as_str(), Some("src/original.ts"));
    assert_eq!(json["line"].as_u64(), Some(2));
    assert!(json["matched_instance"].is_object());
    assert!(json["clone_groups"].is_array());

    let matched_file = json["matched_instance"]["file"]
        .as_str()
        .expect("matched_instance.file should be a string");
    assert!(
        !matched_file.starts_with('/')
            && !matched_file.contains(":\\")
            && !matched_file.contains(":/"),
        "matched_instance.file should be relative, got {matched_file}",
    );
    for group in json["clone_groups"].as_array().expect("clone_groups array") {
        for inst in group["instances"].as_array().expect("instances array") {
            let file = inst["file"].as_str().expect("instance.file string");
            assert!(
                !file.starts_with('/') && !file.contains(":\\") && !file.contains(":/"),
                "instance.file should be relative, got {file}",
            );
        }
    }
}

/// Write a project whose only consumer of an export failed to parse, so the
/// run records `source-parse-degraded` and every reachability finding it
/// produces carries a `reachability_caveats` entry.
///
/// `src/lib.ts` exports `needed`, which nothing the run could read still uses:
/// the file that imports it stops at a syntax error before that import is
/// extracted. The export is therefore reported unused, and the removal rests
/// on a file the run did not fully analyze.
fn write_caveated_export_project(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "mcp-caveat-withholding", "version": "1.0.0", "main": "src/index.ts" }"#,
    )
    .expect("write manifest");
    std::fs::write(
        root.join("src/lib.ts"),
        "export const needed = 1;\nexport const alsoUsed = 2;\n",
    )
    .expect("write library");
    std::fs::write(
        root.join("src/degraded.ts"),
        "import { needed } from \"./lib\";\n\nexport const broken = (): number => {\n  return needed(\n};\n",
    )
    .expect("write unparseable importer");
    std::fs::write(
        root.join("src/index.ts"),
        "import \"./degraded\";\nimport { alsoUsed } from \"./lib\";\n\nexport const run = (): number => alsoUsed;\n",
    )
    .expect("write entry module");
}

fn fix_params(root: &std::path::Path) -> crate::params::FixParams {
    crate::params::FixParams {
        root: Some(root.to_string_lossy().to_string()),
        no_cache: Some(true),
        ..Default::default()
    }
}

/// The caveat withholding is a CLI-side decision, and both MCP fix tools are
/// thin wrappers over that CLI. Nothing pinned that they inherit it, so an
/// agent could have been handed a removal the `fallow fix` command declines.
#[tokio::test]
async fn e2e_fix_preview_withholds_a_removal_the_run_cannot_evidence() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path().join("project");
    write_caveated_export_project(&root);

    let result = run_fix_preview(fix_params(&root))
        .await
        .expect("fix preview runs");
    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));

    assert_eq!(json["dry_run"], true, "{json}");
    assert_eq!(
        json["fixes"][0]["skip_reason"], "low_confidence_incomplete_analysis",
        "{json}"
    );
    assert_eq!(
        json["fixes"][0]["reachability_caveats"],
        serde_json::json!(["incomplete-import-graph"]),
        "{json}"
    );
    assert_eq!(json["skipped_low_confidence_exports"], 1, "{json}");
    assert_eq!(json["total_fixed"], 0, "{json}");
}

/// The withholding is only worth anything on the tool that writes. `fix_apply`
/// must report the same skip AND leave the file on disk untouched.
#[tokio::test]
async fn e2e_fix_apply_inherits_the_withholding_and_writes_nothing() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path().join("project");
    write_caveated_export_project(&root);
    let library = root.join("src/lib.ts");
    let before = std::fs::read_to_string(&library).expect("read library");

    let result = run_fix_apply(fix_params(&root))
        .await
        .expect("fix apply runs");
    assert_eq!(result.is_error, Some(false));

    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));

    assert_eq!(json["dry_run"], false, "{json}");
    assert_eq!(
        json["fixes"][0]["skip_reason"], "low_confidence_incomplete_analysis",
        "{json}"
    );
    assert_eq!(json["total_fixed"], 0, "{json}");
    assert_eq!(
        std::fs::read_to_string(&library).expect("re-read library"),
        before,
        "a withheld removal must not reach the file"
    );
}

/// A baseline whose entries no longer match anything is the run #2676 is
/// about: the `baseline` parameter forces the CLI subprocess, the CLI's
/// advisory goes to stderr where `--quiet` removes it, and its exit 1 becomes
/// a success. Everything the agent could act on then lives in members it was
/// never told to read.
///
/// This drives the real binary rather than a fixture envelope, because the
/// claim is about what a tool call returns end to end, and because the
/// staleness object only exists on a run that actually loaded a baseline.
#[tokio::test]
async fn e2e_analyze_reports_when_the_loaded_baseline_matched_nothing() {
    let bin = fallow_binary();
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path().join("project");
    let source = root.join("src");
    std::fs::create_dir_all(&source).expect("create project");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "stale-baseline-probe", "version": "1.0.0", "private": true }"#,
    )
    .expect("write manifest");
    std::fs::write(
        source.join("library.ts"),
        "export const first = (): number => 1;\nexport const second = (): number => 2;\n",
    )
    .expect("write library");

    let baseline = root.join("baseline.json");
    let _output = tokio::process::Command::new(&bin)
        .args(["dead-code", "--format", "json", "--quiet", "--root"])
        .arg(&root)
        .arg("--save-baseline")
        .arg(&baseline)
        .output()
        .await
        .expect("save the baseline with the CLI");
    assert!(baseline.is_file(), "the run should have written a baseline");

    // Move the file the baseline recorded. Every entry now matches nothing,
    // while the run still produces findings to compare against.
    std::fs::rename(source.join("library.ts"), source.join("renamed.ts"))
        .expect("rename the analyzed file");

    let compare = crate::params::AnalyzeParams {
        root: Some(root.to_string_lossy().to_string()),
        baseline: Some(baseline.to_string_lossy().to_string()),
        ..Default::default()
    };
    let result = run_analyze(compare).await.expect("analyze runs");

    assert_eq!(
        result.is_error,
        Some(false),
        "a stale baseline is a verdict, not a tool failure"
    );
    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("the result must stay parseable: {e}\ntext: {text}"));

    assert_eq!(
        json["baseline_staleness"]["gate_trips"], true,
        "fixture precondition: the baseline should have rotted\n{json}"
    );
}

/// Check the threshold verdict on the typed and grouped routes.
#[tokio::test]
async fn e2e_find_duplication_reports_a_failing_threshold_on_both_routes() {
    let root = fixture_path("duplicate-code");

    let direct = crate::params::FindDuplicationParams {
        root: Some(root.to_string_lossy().to_string()),
        threshold: Some(0.1),
        ..Default::default()
    };
    let grouped = crate::params::FindDuplicationParams {
        root: Some(root.to_string_lossy().to_string()),
        threshold: Some(0.1),
        group_by: Some("directory".to_string()),
        ..Default::default()
    };

    for (label, params) in [("direct", direct), ("grouped", grouped)] {
        let result = run_find_duplication(params)
            .await
            .expect("find_duplication runs");
        assert_eq!(result.is_error, Some(false), "{label}");

        let text = extract_text(&result);
        let json: serde_json::Value = serde_json::from_str(text)
            .unwrap_or_else(|e| panic!("{label} must stay parseable: {e}\ntext: {text}"));

        assert_eq!(
            json["gate_outcomes"]["duplication-threshold"]["status"], "fail",
            "{label} should carry the gate it armed\n{json}"
        );
    }
}

/// Write a project with one real clone pair (`a.ts`, `b.ts`) and one pair that
/// only exists because `link.ts` is a symlink to `real.ts`.
#[cfg(unix)]
fn write_symlink_duplication_project(root: &std::path::Path) {
    let block = |name: &str| {
        (0..4)
            .map(|index| {
                format!(
                    "export function {name}{index}(a: number, b: number): number {{\n  const x = a * {index} + b;\n  const y = x - {index} * b;\n  if (x > y) {{\n    return x + y + {index};\n  }}\n  return x - y - {index};\n}}\n"
                )
            })
            .collect::<Vec<_>>()
            .concat()
    };
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"symlink-duplication"}"#,
    )
    .expect("write package.json");
    std::fs::write(src.join("real.ts"), block("linked")).expect("write real.ts");
    std::os::unix::fs::symlink("real.ts", src.join("link.ts")).expect("link link.ts");
    std::fs::write(src.join("a.ts"), block("copied")).expect("write a.ts");
    std::fs::write(src.join("b.ts"), block("copied")).expect("write b.ts");
}

/// Sorted instance files per clone group of a `find_duplication` response.
#[cfg(unix)]
async fn find_duplication_group_files(
    params: crate::params::FindDuplicationParams,
) -> Vec<Vec<String>> {
    let result = run_find_duplication(params)
        .await
        .expect("find_duplication runs");
    assert_eq!(result.is_error, Some(false));
    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    let mut groups: Vec<Vec<String>> = json["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("findings array in {json}"))
        .iter()
        .map(|group| {
            let mut files: Vec<String> = group["details"]["instances"]
                .as_array()
                .expect("instances array")
                .iter()
                .map(|instance| instance["file"].as_str().expect("file").to_owned())
                .collect();
            files.sort();
            files
        })
        .collect();
    groups.sort();
    groups
}

/// `ignore_symlinks` must reach the engine on the typed `find_duplication` route, in
/// both directions: `true` drops the symlinked instance, and `false` wins over
/// a config `duplication.ignoreSymlinks: true`.
#[cfg(unix)]
#[tokio::test]
async fn e2e_find_duplication_ignore_symlinks_reaches_the_engine() {
    let dir = tempfile::tempdir().expect("temporary project");
    write_symlink_duplication_project(dir.path());
    let params = |ignore_symlinks: Option<bool>| crate::params::FindDuplicationParams {
        root: Some(dir.path().to_string_lossy().to_string()),
        ignore_symlinks,
        no_cache: Some(true),
        ..Default::default()
    };
    let real = vec!["src/a.ts".to_owned(), "src/b.ts".to_owned()];
    let linked = vec!["src/link.ts".to_owned(), "src/real.ts".to_owned()];

    assert_eq!(
        find_duplication_group_files(params(None)).await,
        vec![real.clone()]
    );
    assert_eq!(
        find_duplication_group_files(params(Some(true))).await,
        vec![real.clone()]
    );

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"duplication":{"ignoreSymlinks":true}}"#,
    )
    .expect("write config");
    assert_eq!(
        find_duplication_group_files(params(None)).await,
        vec![real.clone()]
    );
    assert_eq!(
        find_duplication_group_files(params(Some(false))).await,
        vec![real, linked]
    );
}

/// Run the typed analysis and count its findings for one rule.
async fn typed_analyze_count(fixture: &str, filters: &[&str], rule: &str) -> usize {
    let root = Some(fixture_path(fixture).to_string_lossy().to_string());
    let only_rules = Some(filters.iter().map(|t| (*t).to_string()).collect());
    use fallow_types::rules::{Rule, RuleSurface};
    let surface = Rule::from_code(rule)
        .unwrap()
        .descriptor()
        .surface()
        .unwrap();
    let result = match surface {
        RuleSurface::Health | RuleSurface::Security | RuleSurface::Duplication => {
            panic!("expected a check rule")
        }
        RuleSurface::DeadCode => run_analyze(crate::params::AnalyzeParams {
            root,
            only_rules,
            no_cache: Some(true),
            ..Default::default()
        })
        .await
        .unwrap(),
        RuleSurface::Architecture => {
            crate::tools::run_architecture(crate::params::ArchitectureParams {
                root,
                only_rules,
                no_cache: Some(true),
                ..Default::default()
            })
            .await
            .unwrap()
        }
    };
    assert_eq!(result.is_error, Some(false));
    let text = extract_text(&result);
    let json: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("should parse as JSON: {e}\ntext: {text}"));
    json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|row| row["rule"] == rule)
        .count()
}

/// The fixture has one unused file with three export findings and one true
/// finding in a reachable file. Without `unused-file` in `only_rules`, the
/// report does not list the file, so nothing is hidden.
#[tokio::test]
async fn typed_analyze_hides_cascade_findings_only_with_unused_files() {
    let count = |types: &'static [&'static str]| {
        typed_analyze_count("cascade-unused-file", types, "unused-export")
    };
    assert_eq!(count(&["unused-export"]).await, 4);
    assert_eq!(count(&["unused-file", "unused-export"]).await, 1);
}

#[tokio::test]
async fn typed_analyze_keeps_cycle_findings_for_each_cycle_rule() {
    assert_eq!(
        typed_analyze_count(
            "re-export-cycle-2-node",
            &["re-export-cycle"],
            "re-export-cycle"
        )
        .await,
        1,
        "only_rules [re-export-cycle] must return the re-export cycle"
    );
    assert_eq!(
        typed_analyze_count(
            "package-cycle-workspace",
            &["package-cycle"],
            "package-cycle"
        )
        .await,
        1,
        "only_rules [package-cycle] must return the package cycle"
    );
    assert_eq!(
        typed_analyze_count(
            "package-cycle-workspace",
            &["circular-dependency", "package-cycle"],
            "package-cycle"
        )
        .await,
        1,
        "only_rules [circular-dependency, package-cycle] must return the package cycle"
    );
}

fn write_mutation_project(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).expect("src directory");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "mutation-inspect", "private": true, "devDependencies": { "vitest": "4.1.11" } }"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/math.ts"),
        "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
    )
    .expect("math.ts");
    std::fs::write(
        root.join("src/math.test.ts"),
        "import { expect, it } from \"vitest\";\nimport { add } from \"./math\";\n\nit(\"adds\", () => {\n  expect(add(1, 2)).toBe(3);\n});\n",
    )
    .expect("math.test.ts");
}

async fn mutation_inspect_result(params: serde_json::Value) -> (bool, serde_json::Value) {
    let params: crate::params::MutationInspectParams =
        serde_json::from_value(params).expect("inspect params");
    let result = crate::tools::run_mutation_inspect(params)
        .await
        .expect("inspect runs");
    let text = extract_text(&result);
    (
        result.is_error == Some(true),
        serde_json::from_str(text).unwrap_or_else(|_| panic!("inspect JSON: {text}")),
    )
}

async fn mutation_inspect_json(root: &std::path::Path, mutant_id: &str) -> serde_json::Value {
    let (is_error, packet) = mutation_inspect_result(serde_json::json!({
        "mutant_id": mutant_id,
        "report": root.join("plan.json").to_string_lossy(),
        "root": root.to_string_lossy(),
    }))
    .await;
    assert!(!is_error, "{packet}");
    packet
}

async fn plan_text_for_math(root: &std::path::Path) -> String {
    let params: crate::params::MutationPlanParams = serde_json::from_value(serde_json::json!({
        "root": root.to_string_lossy(),
        "paths": ["src/math.ts"],
        "operators": ["arithmetic-operator"],
        "no_cache": true,
    }))
    .expect("plan params");
    let plan = crate::tools::run_mutation_plan(params)
        .await
        .expect("plan runs");
    let plan_text = extract_text(&plan).to_owned();
    assert_ne!(plan.is_error, Some(true), "{plan_text}");
    plan_text
}

/// Without `report`, inspect reads the report that the last run saved in
/// the cache directory of the project, as the CLI
/// does. Before any run, the call gives the no-report error.
#[tokio::test]
async fn e2e_mutation_inspect_without_a_report_reads_the_last_run_report() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write_mutation_project(root);

    let (is_error, body) = mutation_inspect_result(serde_json::json!({
        "mutant_id": "m_0000000000000000",
        "root": root.to_string_lossy(),
    }))
    .await;
    assert!(is_error, "{body}");
    assert_eq!(body["code"], "FALLOW_MUTATION_NO_REPORT", "{body}");

    let plan_text = plan_text_for_math(root).await;
    let last_report = fallow_mutation_runner::mutation::last_mutation_report_path(
        &fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
    )
    .expect("last report path");
    std::fs::create_dir_all(last_report.parent().expect("cache dir")).expect("cache dir");
    std::fs::write(&last_report, &plan_text).expect("last report");
    let plan: serde_json::Value = serde_json::from_str(&plan_text).expect("plan JSON");
    let mutant_id = plan["mutants"][0]["mutant_id"]
        .as_str()
        .expect("the plan has a mutant");

    let (is_error, packet) = mutation_inspect_result(serde_json::json!({
        "mutant_id": format!(" {mutant_id} "),
        "root": root.to_string_lossy(),
    }))
    .await;
    assert!(!is_error, "{packet}");
    assert_eq!(packet["kind"], "mutation-inspect", "{packet}");
    assert_eq!(packet["status"], "fresh", "{packet}");
    assert_eq!(
        packet["mutant_id"], mutant_id,
        "the outer spaces of the ID are removed: {packet}"
    );
}

/// The plan tool output is a valid `--report` input of the inspect tool, and
/// inspect checks the saved digest against the current file: the unchanged
/// file reproduces the mutant code, and an edited file gives a stale packet
/// with no code.
#[tokio::test]
async fn e2e_mutation_inspect_is_fresh_for_the_planned_file_and_stale_after_an_edit() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write_mutation_project(root);

    let plan_text = plan_text_for_math(root).await;
    std::fs::write(root.join("plan.json"), &plan_text).expect("plan.json");
    let plan: serde_json::Value = serde_json::from_str(&plan_text).expect("plan JSON");
    let mutant_id = plan["mutants"][0]["mutant_id"]
        .as_str()
        .expect("the plan has a mutant")
        .to_owned();

    let fresh = mutation_inspect_json(root, &mutant_id).await;
    assert_eq!(fresh["kind"], "mutation-inspect", "{fresh}");
    assert_eq!(fresh["status"], "fresh", "{fresh}");
    assert_eq!(fresh["mutant_id"], mutant_id.as_str());
    assert_eq!(fresh["code"]["original"], "+", "{fresh}");
    assert_eq!(fresh["code"]["replacement"], "-", "{fresh}");
    assert_eq!(fresh["report_sha256"], fresh["current_sha256"], "{fresh}");

    std::fs::write(
        root.join("src/math.ts"),
        "export function add(a: number, b: number): number {\n  return b + a;\n}\n",
    )
    .expect("edit math.ts");
    let stale = mutation_inspect_json(root, &mutant_id).await;
    assert_eq!(stale["status"], "stale", "{stale}");
    assert_eq!(stale["stale_reason"], "source-changed", "{stale}");
    assert!(
        stale["code"].is_null(),
        "a stale packet carries no code: {stale}"
    );
    assert_ne!(stale["report_sha256"], stale["current_sha256"], "{stale}");
}
