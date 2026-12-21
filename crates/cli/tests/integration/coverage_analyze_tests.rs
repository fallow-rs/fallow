#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::common::{fallow_bin, fixture_path, parse_json};
use crate::http_stub::{accept_expected, read_request};

fn serve_once(body: &'static str) -> (String, Arc<Mutex<String>>, thread::JoinHandle<()>) {
    serve_once_status("200 OK", body)
}

fn serve_once_status(
    status: &'static str,
    body: &'static str,
) -> (String, Arc<Mutex<String>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().expect("mock addr");
    let request = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&request);
    let handle = thread::spawn(move || {
        let mut stream = accept_expected(&listener, 1);
        *captured.lock().expect("capture lock") = read_request(&mut stream);
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });
    (format!("http://{addr}"), request, handle)
}

fn cloud_body() -> &'static str {
    r#"{
      "data": {
        "repo": "acme/web",
        "window": { "period_days": 30 },
        "summary": {
          "trace_count": 100,
          "deployments_seen": 2,
          "functions_tracked": 1,
          "functions_hit": 0,
          "functions_unhit": 1,
          "functions_untracked": 0,
          "coverage_percent": 0,
          "last_received_at": "2026-04-30T10:00:00.000Z"
        },
        "functions": [{
          "file_path": "src/covered.ts",
          "function_name": "covered",
          "line_number": 1,
          "start_line": 1,
          "end_line": 3,
          "hit_count": 0,
          "tracking_state": "never_called",
          "never_called_source": "runtime_observed",
          "deployments_observed": 2
        }],
        "warnings": []
      }
    }"#
}

#[test]
fn coverage_analyze_cloud_fetches_percent_encoded_runtime_context() {
    let (endpoint, request, handle) = serve_once(cloud_body());
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = parse_json(&command_output);
    assert_eq!(
        json.pointer("/runtime_coverage/schema_version")
            .and_then(serde_json::Value::as_str),
        Some("1")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/function")
            .and_then(serde_json::Value::as_str),
        Some("covered")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/evidence/test_coverage")
            .and_then(serde_json::Value::as_str),
        Some("unknown")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/evidence/v8_tracking")
            .and_then(serde_json::Value::as_str),
        Some("tracked")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/confidence")
            .and_then(serde_json::Value::as_str),
        Some("high")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/summary/data_source")
            .and_then(serde_json::Value::as_str),
        Some("cloud")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/summary/last_received_at")
            .and_then(serde_json::Value::as_str),
        Some("2026-04-30T10:00:00.000Z")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/summary/capture_quality/instances_observed"),
        None
    );
    let request = request.lock().expect("request lock").clone();
    assert!(
        request.starts_with("GET /v1/coverage/acme%2Fweb/runtime-context?"),
        "request path was not percent-encoded: {request}"
    );
    let lower = request.to_lowercase();
    assert!(
        lower.contains("accept-encoding: gzip"),
        "request did not ask for a gzip body: {request}"
    );
}

#[test]
fn coverage_analyze_cloud_keeps_inventory_backfill_candidates_conservative() {
    let body = r#"{
      "data": {
        "repo": "acme/web",
        "window": { "period_days": 30 },
        "summary": {
          "trace_count": 100,
          "deployments_seen": 2,
          "functions_tracked": 1,
          "functions_hit": 0,
          "functions_unhit": 1,
          "functions_untracked": 0,
          "coverage_percent": 0
        },
        "functions": [{
          "file_path": "src/covered.ts",
          "function_name": "indirectlyCovered",
          "line_number": 5,
          "start_line": 5,
          "end_line": 7,
          "hit_count": 0,
          "tracking_state": "never_called",
          "never_called_source": "inventory_backfill",
          "deployments_observed": 2
        }],
        "warnings": []
      }
    }"#;
    let (endpoint, _request, handle) = serve_once(body);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = crate::common::parse_analysis(&command_output);
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/function")
            .and_then(serde_json::Value::as_str),
        Some("indirectlyCovered")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/verdict")
            .and_then(serde_json::Value::as_str),
        Some("review_required")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/confidence")
            .and_then(serde_json::Value::as_str),
        Some("low")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/actions/0/type")
            .and_then(serde_json::Value::as_str),
        Some("review-runtime")
    );
}

/// Fallow Cloud stores no environment label, so an environment filter
/// cannot narrow the cloud read. The CLI refuses the flag before it sends a
/// request, with the reason.
#[test]
fn coverage_analyze_cloud_refuses_environment_before_the_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind unused port");
    let endpoint = format!("http://{}", listener.local_addr().expect("addr"));
    drop(listener);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--environment",
            "production",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 2, "stderr={}", command_output.stderr);
    let json = parse_json(&command_output);
    let message = json
        .pointer("/message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        message.contains("--environment") && message.contains("no environment label"),
        "message did not explain the refusal: {message}"
    );
}

#[test]
fn coverage_analyze_env_opt_in_enables_cloud() {
    let (endpoint, _request, handle) = serve_once(cloud_body());
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env("FALLOW_RUNTIME_COVERAGE_SOURCE", "cloud")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn coverage_analyze_explain_attaches_meta_block() {
    let (endpoint, _request, handle) = serve_once(cloud_body());
    let output = std::process::Command::new(fallow_bin())
        .args([
            "--explain",
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = parse_json(&command_output);
    assert_eq!(
        json.pointer("/_meta/enums/data_source/0")
            .and_then(serde_json::Value::as_str),
        Some("local")
    );
    assert_eq!(
        json.pointer("/_meta/enums/action_type/0")
            .and_then(serde_json::Value::as_str),
        Some("delete-cold-code")
    );
    assert!(
        json.pointer("/_meta/warnings/cloud_functions_unmatched")
            .and_then(serde_json::Value::as_str)
            .is_some(),
        "expected _meta.warnings.cloud_functions_unmatched to be present"
    );
}

/// A runtime-context answer in the shape that Fallow Cloud sends, with the
/// paths, names and ids changed to the `coverage-gaps` fixture.
const RECORDED_RUNTIME_CONTEXT: &str = include_str!("fixtures/cloud-runtime-context-recorded.json");

#[test]
fn coverage_analyze_cloud_keeps_the_cloud_context_of_each_row() {
    let (endpoint, _request, handle) = serve_once(RECORDED_RUNTIME_CONTEXT);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = crate::common::parse_analysis(&command_output);
    let pointer = |path: &str| json.pointer(path).cloned();

    // Report level: the capabilities of the read.
    let capabilities = pointer("/runtime_coverage/cloud_context/capabilities")
        .expect("report cloud_context.capabilities");
    assert!(
        capabilities
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == "function_errors")),
        "{capabilities}"
    );

    // The called function: a hot path with the production signals.
    assert_eq!(
        pointer("/runtime_coverage/hot_paths/0/function"),
        Some(serde_json::json!("covered"))
    );
    let hot = "/runtime_coverage/hot_paths/0/cloud_context";
    assert_eq!(
        pointer(&format!("{hot}/performance/cpu/state")),
        Some(serde_json::json!("tracked"))
    );
    assert_eq!(
        pointer(&format!("{hot}/performance/browser/state")),
        Some(serde_json::json!("untracked"))
    );
    assert_eq!(
        pointer(&format!("{hot}/errors/state")),
        Some(serde_json::json!("tracked"))
    );
    assert_eq!(
        pointer(&format!("{hot}/branches/ranges_never_run")),
        Some(serde_json::json!(1))
    );
    assert_eq!(
        pointer(&format!("{hot}/covered_by_test")),
        Some(serde_json::json!(true))
    );
    assert_eq!(
        pointer(&format!("{hot}/test_hit_count")),
        Some(serde_json::json!(59248))
    );
    // Fields that the CLI reads stay in their own place, not in the copy.
    assert_eq!(pointer(&format!("{hot}/file_path")), None);
    assert_eq!(pointer(&format!("{hot}/hit_count")), None);

    // The never_called function: a finding with the same signals.
    assert_eq!(
        pointer("/runtime_coverage/findings/0/function"),
        Some(serde_json::json!("indirectlyCovered"))
    );
    let finding = "/runtime_coverage/findings/0/cloud_context";
    assert_eq!(
        pointer(&format!("{finding}/errors/state")),
        Some(serde_json::json!("tracked"))
    );
    assert_eq!(
        pointer(&format!("{finding}/covered_by_test")),
        Some(serde_json::Value::Null)
    );

    // The blast-radius row: the production callers.
    assert_eq!(
        pointer("/runtime_coverage/blast_radius/0/cloud_context/production_callers/0/function"),
        Some(serde_json::json!("app"))
    );
    assert_eq!(
        pointer("/runtime_coverage/blast_radius/0/cloud_context/test_caller_count"),
        Some(serde_json::json!(0))
    );
}

/// One never-called function that only a test file references.
const TEST_ONLY_BODY: &str = r#"{
  "data": {
    "repo": "acme/web",
    "window": { "period_days": 30 },
    "summary": {
      "trace_count": 100, "deployments_seen": 2, "functions_tracked": 1,
      "functions_hit": 0, "functions_unhit": 1, "functions_untracked": 0,
      "coverage_percent": 0, "last_received_at": "2026-04-30T10:00:00.000Z"
    },
    "functions": [{
      "file_path": "src/helpers.ts", "function_name": "resetForTests",
      "line_number": 1, "start_line": 1, "end_line": 3, "hit_count": 0,
      "tracking_state": "never_called", "never_called_source": "runtime_observed",
      "deployments_observed": 2
    }],
    "warnings": []
  }
}"#;

#[test]
fn coverage_analyze_rejects_conflicting_production_flags_across_subcommands() {
    for (first, last) in [
        ("--no-production", "--production"),
        ("--production", "--no-production"),
    ] {
        let mut cmd = crate::common::fallow_command();
        cmd.args([
            first, "coverage", "analyze", last, "--format", "json", "--quiet",
        ]);
        let output = crate::common::execute_command(cmd);
        assert_eq!(output.code, 2, "{} {}", output.stdout, output.stderr);
        let error = parse_json(&output);
        let message = error["message"].as_str().expect("input error");
        assert!(
            message.contains("--production") && message.contains("--no-production"),
            "{error}"
        );
    }
}

/// Only the production analysis needs the full-tree comparison to find the test caller.
#[test]
fn coverage_analyze_production_precedence() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fixture","type":"module","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/helpers.ts"),
        "export const resetForTests = () => {\n  return 'reset';\n};\n\nexport const handler = (input: string) => input.trim();\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/helpers.test.ts"),
        "import { resetForTests } from './helpers';\n\nresetForTests();\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { handler } from './helpers';\n\nexport const main = (input: string) => handler(input);\n",
    )
    .unwrap();
    crate::common::git(root, &["init", "-q"]);
    super::command_production_rule_tests::production_cases(root, |mut cmd, production| {
        let (endpoint, _request, handle) = serve_once(TEST_ONLY_BODY);
        cmd.args(["coverage", "analyze", "--cloud", "--repo", "acme/web"])
            .args(["--api-endpoint", &endpoint, "--format", "json", "--quiet"])
            .env("FALLOW_API_KEY", "fallow_live_test")
            .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE");
        let output = crate::common::execute_command(cmd);
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
        handle.join().expect("server joins");
        let json = crate::common::parse_analysis(&output);
        let finding = &json["runtime_coverage"]["findings"][0];
        assert_eq!(finding["function"], "resetForTests", "{json}");
        assert_eq!(
            finding["evidence"]["test_only_reference"],
            serde_json::json!(production.then_some(true)),
            "{json}"
        );
    });
}

/// `--output-file` writes the report of `coverage analyze` to the file, for
/// both output formats, and leaves stdout empty (issue #6329).
#[test]
fn coverage_analyze_writes_the_report_to_output_file() {
    for format in ["json", "human"] {
        let (endpoint, _request, handle) = serve_once(cloud_body());
        let dir = tempfile::tempdir().expect("temp dir");
        let report = dir.path().join("report.out");
        let output = std::process::Command::new(fallow_bin())
            .args([
                "coverage",
                "analyze",
                "--cloud",
                "--repo",
                "acme/web",
                "--api-endpoint",
                &endpoint,
                "--format",
                format,
                "--output-file",
            ])
            .arg(&report)
            .arg("--root")
            .arg(fixture_path("coverage-gaps"))
            .env("NO_COLOR", "1")
            .env("RUST_LOG", "")
            .env("FALLOW_API_KEY", "fallow_live_test")
            .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
            .output()
            .expect("run fallow");
        // Check the exit code first: on a startup error the stub server
        // waits for a request that never comes.
        let command_output = crate::common::CommandOutput::from_process(output);
        assert_eq!(
            command_output.code, 0,
            "format={format} stderr={}",
            command_output.stderr
        );
        handle.join().expect("server joins");
        assert_eq!(command_output.stdout, "", "format={format}");
        let written = std::fs::read_to_string(&report).expect("report file exists");
        if format == "json" {
            let json: serde_json::Value = serde_json::from_str(&written).expect("valid JSON");
            assert_eq!(
                json.pointer("/runtime_coverage/findings/0/function")
                    .and_then(serde_json::Value::as_str),
                Some("covered")
            );
        } else {
            assert!(
                written.contains("Runtime coverage:") && written.contains("covered"),
                "human report={written}"
            );
        }
    }
}

/// `coverage analyze` has no SARIF report, so the startup check refuses
/// `--format sarif --output-file` before it opens, and so empties, the file.
#[test]
fn coverage_analyze_refuses_an_unsupported_format_before_it_opens_the_output_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let report = dir.path().join("report.sarif");
    std::fs::write(&report, "previous report").expect("write report");
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--runtime-coverage",
            "coverage.json",
            "--format",
            "sarif",
            "--output-file",
        ])
        .arg(&report)
        .arg("--root")
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 2, "stderr={}", command_output.stderr);
    assert!(
        command_output
            .stderr
            .contains("`--format json` or `--format human`"),
        "stderr={}",
        command_output.stderr
    );
    assert_eq!(
        std::fs::read_to_string(&report).expect("report"),
        "previous report"
    );
}

const CONFIDENCE_CAP_BODY: &str = r#"{
  "data": {
    "repo": "acme/web",
    "window": { "period_days": 30 },
    "confidence_cap": {
      "max": "medium",
      "reasons": ["deployment_younger_than_6h", "trace_count_below_minimum"]
    },
    "summary": {
      "trace_count": 100,
      "deployments_seen": 1,
      "functions_tracked": 1,
      "functions_hit": 0,
      "functions_unhit": 1,
      "functions_untracked": 0,
      "coverage_percent": 0,
      "last_received_at": "2026-12-13T10:00:00.000Z"
    },
    "functions": [{
      "file_path": "src/covered.ts",
      "function_name": "covered",
      "line_number": 1,
      "start_line": 1,
      "end_line": 3,
      "hit_count": 0,
      "tracking_state": "never_called",
      "never_called_source": "runtime_observed",
      "deployments_observed": 1
    }],
    "warnings": []
  }
}"#;

#[test]
fn coverage_analyze_cloud_applies_confidence_cap_in_json() {
    let (endpoint, _request, handle) = serve_once(CONFIDENCE_CAP_BODY);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = crate::common::parse_analysis(&command_output);
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/confidence")
            .and_then(serde_json::Value::as_str),
        Some("medium")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/findings/0/verdict")
            .and_then(serde_json::Value::as_str),
        Some("review_required")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/summary/confidence_cap/max")
            .and_then(serde_json::Value::as_str),
        Some("medium")
    );
    assert_eq!(
        json.pointer("/runtime_coverage/cloud_context/confidence_cap/max")
            .and_then(serde_json::Value::as_str),
        Some("medium")
    );
}

/// `used` calls `cold` in a branch that production did not run. No other
/// module imports `cold` or `dead`, and only `dead` has no caller.
#[test]
fn coverage_analyze_cloud_keeps_an_export_with_a_same_file_caller() {
    let project = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(project.path().join("src")).expect("src dir");
    for (path, text) in [
        (
            "package.json",
            r#"{"name":"demo","type":"module","main":"src/index.ts"}"#,
        ),
        ("src/index.ts", "import { used } from './lib';\nused();\n"),
        (
            "src/lib.ts",
            "export function used(x?: number) { return x === 99 ? cold() : 1; }\n\
             export function cold() { return 2; }\n\
             export function dead() { return 3; }\n",
        ),
    ] {
        std::fs::write(project.path().join(path), text).expect("fixture file");
    }
    let (endpoint, _request, handle) = serve_once(
        r#"{ "data": {
          "repo": "acme/web",
          "window": { "period_days": 30 },
          "summary": { "trace_count": 100, "deployments_seen": 1, "functions_tracked": 3 },
          "functions": [
            { "file_path": "src/lib.ts", "function_name": "used", "start_line": 1, "end_line": 1,
              "hit_count": 50, "tracking_state": "called" },
            { "file_path": "src/lib.ts", "function_name": "cold", "start_line": 2, "end_line": 2,
              "hit_count": 0, "tracking_state": "never_called",
              "never_called_source": "runtime_observed" },
            { "file_path": "src/lib.ts", "function_name": "dead", "start_line": 3, "end_line": 3,
              "hit_count": 0, "tracking_state": "never_called",
              "never_called_source": "runtime_observed" }
          ]
        } }"#,
    );
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
            "--root",
        ])
        .arg(project.path())
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    let json = crate::common::parse_analysis(&command_output);
    let verdicts: Vec<(&str, &str)> = json
        .pointer("/runtime_coverage/findings")
        .and_then(serde_json::Value::as_array)
        .expect("findings")
        .iter()
        .map(|finding| {
            (
                finding["function"].as_str().unwrap_or_default(),
                finding["verdict"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        [("dead", "safe_to_delete"), ("cold", "review_required")]
    );
}

#[test]
fn coverage_analyze_cloud_prints_confidence_cap_reasons_in_human_output() {
    let (endpoint, _request, handle) = serve_once(CONFIDENCE_CAP_BODY);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "human",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_eq!(command_output.code, 0, "stderr={}", command_output.stderr);
    assert!(
        command_output.stdout.contains(
            "confidence capped at medium (deployment observed for less than 6h, fewer than 10,000 production observations)"
        ),
        "stdout={}",
        command_output.stdout
    );
}

#[test]
fn coverage_analyze_cloud_displays_unknown_project_candidates() {
    let body = r#"{
      "error": {
        "code": "unknown_project",
        "legacy_code": "repo_not_found",
        "message": "No project \"acme/wrong\" in this organization.",
        "param": "repo",
        "retryable": false,
        "candidates": [
          { "repo": "my-service-api", "last_received_at": "2026-12-13T12:40:11Z" }
        ]
      }
    }"#;
    let (endpoint, _request, handle) = serve_once_status("404 Not Found", body);
    let output = std::process::Command::new(fallow_bin())
        .args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/wrong",
            "--api-endpoint",
            &endpoint,
            "--format",
            "human",
            "--root",
        ])
        .arg(fixture_path("coverage-gaps"))
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
        .output()
        .expect("run fallow");
    handle.join().expect("server joins");
    let command_output = crate::common::CommandOutput::from_process(output);
    assert_ne!(command_output.code, 0);
    assert!(
        command_output
            .stderr
            .contains("my-service-api (last received 2026-12-13T12:40:11Z)"),
        "stderr={}",
        command_output.stderr
    );
    assert!(
        command_output.stderr.contains("--repo <name>"),
        "stderr={}",
        command_output.stderr
    );
}

#[test]
fn coverage_analyze_cloud_http_error_preserves_output_file() {
    let body = r#"{"error":{"code":"unauthorized","message":"Invalid API key"}}"#;
    for format in ["json", "human"] {
        let dir = tempfile::tempdir().expect("temp dir");
        let existing = dir.path().join("report.json");
        std::fs::write(&existing, "previous report\n").expect("seed existing report");
        let missing = dir.path().join("missing.json");

        for (target, existed) in [(&existing, true), (&missing, false)] {
            let (endpoint, _request, handle) = serve_once_status("401 Unauthorized", body);
            let output = std::process::Command::new(fallow_bin())
                .args([
                    "coverage",
                    "analyze",
                    "--cloud",
                    "--repo",
                    "acme/web",
                    "--api-endpoint",
                    &endpoint,
                    "--format",
                    format,
                    "--output-file",
                ])
                .arg(target)
                .arg("--root")
                .arg(fixture_path("coverage-gaps"))
                .env("NO_COLOR", "1")
                .env("RUST_LOG", "")
                .env("FALLOW_API_KEY", "fallow_live_test")
                .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE")
                .output()
                .expect("run fallow");
            handle.join().expect("server joins");
            let command_output = crate::common::CommandOutput::from_process(output);
            assert_eq!(
                command_output.code, 3,
                "format={format} stderr={}",
                command_output.stderr
            );
            assert!(
                !command_output.stderr.contains("Report written to"),
                "stderr={}",
                command_output.stderr
            );
            if existed {
                assert_eq!(
                    std::fs::read(target).expect("existing file preserved"),
                    b"previous report\n",
                    "format={format} must preserve existing file bytes"
                );
            } else {
                assert!(
                    !target.exists(),
                    "format={format} must not create missing output file on HTTP failure"
                );
            }
        }
    }
}

#[test]
fn coverage_analyze_cloud_missing_api_key_preserves_output_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("create fake home");
    let existing = dir.path().join("report.json");
    std::fs::write(&existing, "previous report\n").expect("seed existing report");
    let missing = dir.path().join("missing.json");

    for (target, existed) in [(&existing, true), (&missing, false)] {
        let mut cmd = crate::common::fallow_command();
        cmd.args([
            "coverage",
            "analyze",
            "--cloud",
            "--repo",
            "acme/web",
            "--format",
            "json",
            "--output-file",
        ])
        .arg(target)
        .arg("--root")
        .arg(fixture_path("coverage-gaps"))
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env_remove("FALLOW_API_KEY")
        .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE");
        let command_output = crate::common::execute_command(cmd);
        assert_eq!(
            command_output.code, 3,
            "stdout={} stderr={}",
            command_output.stdout, command_output.stderr
        );
        assert!(
            !command_output.stderr.contains("Report written to"),
            "stderr={}",
            command_output.stderr
        );
        if existed {
            assert_eq!(
                std::fs::read(target).expect("existing file preserved"),
                b"previous report\n",
                "must preserve existing file bytes when API key is missing"
            );
        } else {
            assert!(
                !target.exists(),
                "must not create missing output file when API key is missing"
            );
        }
    }
}
