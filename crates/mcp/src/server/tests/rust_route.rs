//! The server handlers pick the Rust route from the root, and only from it.

use std::path::{Path, PathBuf};

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;

use super::super::FallowMcp;
use crate::params::{
    AnalyzeParams, CodeExecuteParams, FindDuplicationParams, MutationInspectParams,
    MutationPlanParams, ProjectInfoParams,
};
use crate::tools::cargo_contract;

/// A stub binary that writes its arguments to `args.txt` and prints `stdout`.
fn stub(dir: &Path, name: &str, stdout: &str) -> PathBuf {
    let report = dir.join(format!("{name}.json"));
    std::fs::write(&report, stdout).expect("write report");
    let binary = dir.join(name);
    fallow_engine::stub_executable::write_stub_executable(
        &binary,
        &format!(
            "#!/bin/sh\necho \"$@\" > '{}'\ncat '{}'\n",
            dir.join(format!("{name}.args")).display(),
            report.display()
        ),
    );
    binary
}

struct Fixture {
    dir: tempfile::TempDir,
    server: FallowMcp,
}

impl Fixture {
    fn new(manifests: &[&str]) -> Self {
        Self::for_route(manifests, "check")
    }

    fn for_route(manifests: &[&str], id: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        for manifest in manifests {
            let content = if *manifest == "package.json" {
                "{}"
            } else {
                ""
            };
            std::fs::write(dir.path().join(manifest), content).expect("write manifest");
        }
        let tools = dir.path().join("bin");
        std::fs::create_dir(&tools).expect("bin dir");
        let fallow = stub(&tools, "fallow", r#"{"protocol_version":1,"kind":"js"}"#);
        let cargo_fallow = stub(
            &tools,
            "cargo-fallow",
            &cargo_contract::route(id).report().to_string(),
        );
        let server = FallowMcp {
            binary: fallow.to_string_lossy().into_owned(),
            cargo_fallow: cargo_fallow.to_string_lossy().into_owned(),
            tool_router: FallowMcp::public_router(),
            confirm_timeout: crate::tools::CONFIRM_TIMEOUT,
            tasks: crate::tasks::TaskStore::new(),
            code_mode_worker: None,
            roots: crate::root_scope::RootGuard::with_allow_any(true),
            scope: crate::scope::ServerScope::all(),
            concurrency: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            feedback_confirmations: crate::tools::PendingFeedbackConfirmations::new(),
            allow_remote_extends: false,
        };
        Self { dir, server }
    }

    fn root(&self) -> String {
        self.dir.path().to_string_lossy().into_owned()
    }

    /// The arguments of the last run of `binary`, or `None` when it never ran.
    fn args_of(&self, binary: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join("bin").join(format!("{binary}.args"))).ok()
    }
}

fn json_of(result: &CallToolResult) -> serde_json::Value {
    let text: String = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.clone()))
        .collect();
    serde_json::from_str(&text).expect("json result")
}

#[tokio::test]
async fn analyze_on_a_rust_root_runs_the_combined_check() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    let params = AnalyzeParams {
        root: Some(fixture.root()),
        ..AnalyzeParams::default()
    };
    let result = fixture
        .server
        .run_analyze(Parameters(params))
        .await
        .expect("result");
    assert_eq!(json_of(&result)["language"], "rust");
    let args = fixture.args_of("cargo-fallow").expect("cargo-fallow ran");
    assert!(args.starts_with("check --manifest-path="), "{args}");
    assert!(args.ends_with("--only=deps --only=visibility\n"), "{args}");
}

#[tokio::test]
async fn project_info_on_a_rust_root_is_a_typed_error_that_runs_nothing() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    let params = ProjectInfoParams {
        root: Some(fixture.root()),
        ..ProjectInfoParams::default()
    };
    let result = fixture
        .server
        .project_info(Parameters(params))
        .await
        .expect("result");
    assert_eq!(result.is_error, Some(true));
    let value = json_of(&result);
    assert_eq!(value["code"], "FALLOW_RUST_UNSUPPORTED_TOOL");
    assert!(
        value["help"]
            .as_str()
            .is_some_and(|help| help.contains("analyze"))
    );
    assert_eq!(fixture.args_of("cargo-fallow"), None);
    assert_eq!(fixture.args_of("fallow"), None);
}

#[tokio::test]
async fn mutation_plan_on_a_rust_root_lists_the_mutants() {
    let fixture = Fixture::for_route(&["Cargo.toml"], "mutants-list");
    let params = MutationPlanParams {
        root: Some(fixture.root()),
        package: Some("core".into()),
        ..MutationPlanParams::default()
    };
    let result = fixture
        .server
        .mutation_plan(Parameters(params))
        .await
        .expect("result");
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let args = fixture.args_of("cargo-fallow").expect("cargo-fallow ran");
    assert!(args.starts_with("mutants --manifest-path="), "{args}");
    assert!(args.ends_with("--list --package=core\n"), "{args}");
}

#[tokio::test]
async fn a_mixed_root_keeps_the_javascript_route_and_gets_a_warning() {
    let fixture = Fixture::new(&["Cargo.toml", "package.json"]);
    let params = FindDuplicationParams {
        root: Some(fixture.root()),
        ..FindDuplicationParams::default()
    };
    let result = fixture
        .server
        .find_duplication(Parameters(params))
        .await
        .expect("result");
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let value = json_of(&result);
    let warnings = value["warnings"].as_array().expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().is_some_and(|w| w.contains("cargo fallow"))),
        "{value}"
    );
    assert_eq!(fixture.args_of("cargo-fallow"), None);
}

#[tokio::test]
async fn mutation_inspect_on_a_rust_root_reads_the_cache_only() {
    let fixture = Fixture::for_route(&["Cargo.toml"], "mutants-inspect");
    let params = MutationInspectParams {
        mutant_id: "m-1".into(),
        report: None,
        mutants: None,
        root: Some(fixture.root()),
        config: None,
        allow_remote_extends: None,
        package: Some("core".into()),
    };
    let result = fixture
        .server
        .mutation_inspect(Parameters(params))
        .await
        .expect("result");
    assert_eq!(json_of(&result)["language"], "rust");
    let args = fixture.args_of("cargo-fallow").expect("cargo-fallow ran");
    assert!(
        args.ends_with("--package=core --inspect=m-1 --no-build\n"),
        "{args}"
    );
}

/// The test process runs in `crates/mcp`, a Cargo package with no
/// `package.json`. A call without a root so takes the route of the server
/// folder, as a server that an agent starts in a Rust workspace does.
#[tokio::test]
async fn a_call_without_a_root_takes_the_route_of_the_server_folder() {
    let fixture = Fixture::for_route(&[], "dupes");
    let result = fixture
        .server
        .find_duplication(Parameters(FindDuplicationParams::default()))
        .await
        .expect("result");
    assert_eq!(json_of(&result)["language"], "rust");
    let args = fixture.args_of("cargo-fallow").expect("cargo-fallow ran");
    assert!(
        args.starts_with("dupes --manifest-path=./Cargo.toml"),
        "{args}"
    );

    let params = CodeExecuteParams {
        code: "return 1;".into(),
        root: None,
        timeout_ms: Some(5_000),
        max_output_bytes: None,
    };
    let result = fixture
        .server
        .code_execute(Parameters(params))
        .await
        .expect("result");
    assert_eq!(result.is_error, Some(true));
    assert_eq!(json_of(&result)["code"], "FALLOW_RUST_UNSUPPORTED_TOOL");
}

fn json_args(value: serde_json::Value) -> crate::routes::Arguments {
    match value {
        serde_json::Value::Object(map) => map,
        other => panic!("arguments must be a JSON object, got {other}"),
    }
}

#[tokio::test]
async fn combined_analyze_on_a_cargo_root_returns_unsupported_and_lists_supported_kinds() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    let result = fixture
        .server
        .dispatch(
            "analyze",
            json_args(serde_json::json!({ "root": fixture.root() })),
        )
        .await
        .expect("result");
    assert_eq!(result.is_error, Some(true), "{result:?}");
    let value = json_of(&result);
    assert_eq!(value["code"], "FALLOW_RUST_UNSUPPORTED_TOOL", "{value}");
    let help = value["help"].as_str().expect("help string");
    for supported in ["dead-code", "architecture", "health", "duplication"] {
        assert!(
            help.contains(supported),
            "help must list {supported}: {help}"
        );
    }
    assert_eq!(fixture.args_of("cargo-fallow"), None);
}

#[tokio::test]
async fn js_only_analyses_on_a_cargo_root_return_typed_unsupported_error() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    let root = fixture.root();
    let cases = [
        (
            "analyze",
            serde_json::json!({ "kind": "flags", "root": root }),
        ),
        ("security", serde_json::json!({ "root": root })),
        (
            "inspect",
            serde_json::json!({ "kind": "file", "file": "src/lib.rs", "root": root }),
        ),
        (
            "trace",
            serde_json::json!({ "kind": "import-path", "from": "src/a.rs", "to": "src/b.rs", "root": root }),
        ),
        (
            "project",
            serde_json::json!({ "kind": "suppressions", "root": root }),
        ),
        (
            "audit",
            serde_json::json!({ "kind": "report", "root": root }),
        ),
    ];
    for (tool, args) in cases {
        let result = fixture
            .server
            .dispatch(tool, json_args(args))
            .await
            .expect("result");
        assert_eq!(
            result.is_error,
            Some(true),
            "{tool} on a Cargo-only root must fail: {result:?}"
        );
        let value = json_of(&result);
        assert_eq!(
            value["code"], "FALLOW_RUST_UNSUPPORTED_TOOL",
            "{tool} must return FALLOW_RUST_UNSUPPORTED_TOOL: {value}"
        );
    }

    let fix_result = fixture
        .server
        .fix_preview(Parameters(crate::params::FixParams {
            root: Some(fixture.root()),
            ..crate::params::FixParams::default()
        }))
        .await
        .expect("fix_preview result");
    assert_eq!(fix_result.is_error, Some(true), "{fix_result:?}");
    assert_eq!(json_of(&fix_result)["code"], "FALLOW_RUST_UNSUPPORTED_TOOL");
    assert_eq!(fixture.args_of("cargo-fallow"), None);
}

#[tokio::test]
async fn cargo_root_preserves_config_only_project_boundaries_and_guard() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    std::fs::write(
        fixture.dir.path().join(".fallowrc.json"),
        r#"{
            "boundaries": {
                "zones": [
                    { "name": "app", "patterns": ["src/app/**"] },
                    { "name": "shared", "patterns": ["src/shared/**"] }
                ],
                "rules": [
                    { "from": "app", "allow": ["shared"] }
                ]
            }
        }"#,
    )
    .expect("write config");

    let boundaries = fixture
        .server
        .dispatch(
            "project",
            json_args(serde_json::json!({ "kind": "boundaries", "root": fixture.root() })),
        )
        .await
        .expect("boundaries result");
    assert_ne!(boundaries.is_error, Some(true), "{boundaries:?}");
    assert_eq!(json_of(&boundaries)["boundaries"]["zone_count"], 2);

    let guard = fixture
        .server
        .guard(Parameters(crate::params::GuardParams {
            files: vec!["src/app/main.ts".to_owned()],
            root: Some(fixture.root()),
            allow_remote_extends: None,
            max_output_bytes: None,
        }))
        .await
        .expect("guard result");
    assert_ne!(guard.is_error, Some(true), "{guard:?}");
}

#[tokio::test]
async fn mixed_and_js_only_roots_still_run_combined_analyze() {
    let mixed = Fixture::new(&["Cargo.toml", "package.json"]);
    std::fs::create_dir_all(mixed.dir.path().join("src")).expect("create src");
    std::fs::write(
        mixed.dir.path().join("src/index.ts"),
        "export const a = 1;\n",
    )
    .expect("write ts");
    let mixed_result = mixed
        .server
        .dispatch(
            "analyze",
            json_args(serde_json::json!({ "root": mixed.root(), "no_cache": true })),
        )
        .await
        .expect("mixed result");
    assert_ne!(mixed_result.is_error, Some(true), "{mixed_result:?}");
    let mixed_json = json_of(&mixed_result);
    let warnings = mixed_json["warnings"].as_array().expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|s| s.contains("cargo fallow"))),
        "{mixed_json}"
    );

    let js = Fixture::new(&["package.json"]);
    std::fs::create_dir_all(js.dir.path().join("src")).expect("create src");
    std::fs::write(js.dir.path().join("src/index.ts"), "export const a = 1;\n").expect("write ts");
    let js_result = js
        .server
        .dispatch(
            "analyze",
            json_args(serde_json::json!({ "root": js.root(), "no_cache": true })),
        )
        .await
        .expect("js result");
    assert_ne!(js_result.is_error, Some(true), "{js_result:?}");
    let js_json = json_of(&js_result);
    assert!(
        js_json
            .get("warnings")
            .and_then(serde_json::Value::as_array)
            .is_none_or(|w| !w
                .iter()
                .any(|item| item.as_str().is_some_and(|s| s.contains("cargo fallow")))),
        "{js_json}"
    );
}

#[tokio::test]
async fn cargo_root_with_ts_files_and_no_package_json_is_classified_as_mixed() {
    let fixture = Fixture::new(&["Cargo.toml"]);
    std::fs::create_dir_all(fixture.dir.path().join("fixtures")).expect("create fixtures");
    std::fs::write(
        fixture.dir.path().join("fixtures/representative-types.ts"),
        "export const sample = 1;\n",
    )
    .expect("write ts");

    let combined = fixture
        .server
        .dispatch(
            "analyze",
            json_args(serde_json::json!({ "root": fixture.root(), "no_cache": true })),
        )
        .await
        .expect("combined result");
    assert_ne!(combined.is_error, Some(true), "{combined:?}");
    let combined_json = json_of(&combined);
    let warnings = combined_json["warnings"]
        .as_array()
        .expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|s| s.contains("cargo fallow"))),
        "{combined_json}"
    );
    assert_eq!(fixture.args_of("cargo-fallow"), None);
}
