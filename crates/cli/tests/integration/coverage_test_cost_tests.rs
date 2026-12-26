#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! End-to-end CLI integration tests for `fallow coverage upload-test-intelligence`
//! and `fallow coverage test-cost-report` against a local mock HTTP server.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

use tempfile::TempDir;

use crate::common::{CommandOutput, fallow_bin, parse_json};
use crate::http_stub::{accept_expected, read_request};

struct MockResponse {
    status: u16,
    body: String,
}

impl MockResponse {
    fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.to_owned(),
        }
    }
}

type Captured = Arc<Mutex<Vec<String>>>;

fn serve(responses: Vec<MockResponse>) -> (String, Captured, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().expect("mock addr");
    let captured: Captured = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    let handle = thread::spawn(move || {
        for (index, response) in responses.into_iter().enumerate() {
            let mut stream = accept_expected(&listener, index + 1);
            let request = read_request(&mut stream);
            sink.lock().expect("capture lock").push(request);
            write_response(&mut stream, &response);
        }
    });
    (format!("http://{addr}"), captured, handle)
}

fn write_response(stream: &mut TcpStream, response: &MockResponse) {
    let body = response.body.as_bytes();
    let head = format!(
        "HTTP/1.1 {} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        response.status,
        body.len()
    );
    stream.write_all(head.as_bytes()).expect("write head");
    stream.write_all(body).expect("write body");
}

fn run_cli(args: &[&str], root: &Path) -> CommandOutput {
    let mut cmd = Command::new(fallow_bin());
    cmd.args(args)
        .arg("--root")
        .arg(root)
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_KEY", "fallow_live_test")
        .env("FALLOW_AGENT_SOURCE", "none")
        .env_remove("FALLOW_API_URL")
        .env_remove("FALLOW_REPO");
    CommandOutput::from_process(cmd.output().expect("run fallow"))
}

fn create_test_project() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"tc-fixture","main":"src/index.ts","devDependencies":{"vitest":"3.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "export { compute } from './math';\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/helper.ts"),
        "export function double(n: number) { return n * 2; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/math.ts"),
        "import { double } from './helper';\nexport function compute(n: number) { return double(n) + 1; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/test-helper.ts"),
        "export { compute } from './math';\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/math.test.ts"),
        "import { compute } from './test-helper';\ncompute(2);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/orphan.test.ts"), "export const x = 1;\n").unwrap();

    // Vitest/Jest JSON timings file.
    let abs_math_test = root.join("src/math.test.ts");
    let timings_json = serde_json::json!({
        "testResults": [
            {
                "name": abs_math_test.to_string_lossy(),
                "startTime": 1000,
                "endTime": 2250.5,
                "assertionResults": [{"title": "computes"}, {"title": "doubles"}]
            },
            {
                "name": "./src/orphan.test.ts",
                "startTime": 2000,
                "endTime": 2500,
                "assertionResults": [{"title": "noop"}]
            }
        ]
    });
    std::fs::write(
        root.join("timings.json"),
        serde_json::to_string_pretty(&timings_json).unwrap(),
    )
    .unwrap();

    // Mutation report JSON (complete kill-matrix records).
    let mutation_json = serde_json::json!({
        "mutants": [
            {
                "file": "src/math.ts",
                "status": "killed",
                "killed_by": "src/math.test.ts::computes",
                "killing_tests": ["src/math.test.ts::computes"],
                "covering_tests": ["src/math.test.ts::computes"],
                "kill_matrix_complete": true
            },
            {
                "file": "src/helper.ts",
                "status": "survived",
                "killing_tests": [],
                "covering_tests": ["src/math.test.ts::doubles"],
                "kill_matrix_complete": true
            }
        ]
    });
    std::fs::write(
        root.join("mutation.json"),
        serde_json::to_string_pretty(&mutation_json).unwrap(),
    )
    .unwrap();

    dir
}

#[test]
fn upload_test_intelligence_dry_run_json_joins_reach_and_mutation() {
    let project = create_test_project();
    let timings = project.path().join("timings.json");
    let mutation = project.path().join("mutation.json");

    let output = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            timings.to_str().unwrap(),
            "--mutation-report",
            mutation.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--dry-run",
            "--format",
            "json",
        ],
        project.path(),
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);

    let json = parse_json(&output);
    assert_eq!(json["gitSha"], "abc1234");
    let tests = json["tests"].as_array().expect("tests array");
    assert_eq!(tests.len(), 2);

    assert_eq!(tests[0]["testFile"], "src/math.test.ts");
    assert_eq!(tests[0]["durationMs"], 1250.5);
    assert_eq!(tests[0]["testCount"], 2);
    assert_eq!(
        tests[0]["reachedProductionFiles"],
        serde_json::json!(["src/helper.ts", "src/math.ts"])
    );
    assert_eq!(tests[0]["mutantsKilled"], 1);
    assert_eq!(tests[0]["mutantsSurvived"], 1);
    assert_eq!(tests[0]["mutantsTotal"], 2);

    assert_eq!(tests[1]["testFile"], "src/orphan.test.ts");
    assert_eq!(tests[1]["durationMs"], 500.0);
    assert_eq!(tests[1]["reachedProductionFiles"], serde_json::json!([]));
    assert!(tests[1].get("mutantsKilled").is_none());
    assert!(tests[1].get("mutantsSurvived").is_none());
    assert!(tests[1].get("mutantsTotal").is_none());
}

#[test]
fn upload_test_intelligence_posts_payload_to_cloud_endpoint() {
    let project = create_test_project();
    let timings = project.path().join("timings.json");
    let (endpoint, captured, handle) = serve(vec![MockResponse::json(
        201,
        r#"{"data":{"gitSha":"deadbeef","testCount":2,"totalDurationMs":1750.5}}"#,
    )]);

    let output = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            timings.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--sha",
            "deadbeef",
            "--api-endpoint",
            &endpoint,
            "--allow-dirty",
            "--format",
            "json",
        ],
        project.path(),
    );
    handle.join().expect("server thread");
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);

    let json = parse_json(&output);
    assert_eq!(json["data"]["gitSha"], "deadbeef");
    assert_eq!(json["data"]["testCount"], 2);

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert!(
        req.starts_with("POST /v1/coverage/acme%2Fweb/test-intelligence "),
        "unexpected request line: {req}"
    );
    assert!(
        req.to_ascii_lowercase()
            .contains("authorization: bearer fallow_live_test"),
        "missing auth header: {req}"
    );
    let body_str = req.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    let body: serde_json::Value = serde_json::from_str(body_str).expect("valid posted JSON");
    assert_eq!(body["gitSha"], "deadbeef");
    assert_eq!(body["tests"].as_array().unwrap().len(), 2);
}

#[test]
fn upload_test_intelligence_maps_400_and_413_exit_codes() {
    let project = create_test_project();
    let timings = project.path().join("timings.json");

    let (endpoint_400, _, h1) = serve(vec![MockResponse::json(
        400,
        r#"{"error":true,"message":"invalid testFile","code":"bad_request"}"#,
    )]);
    let out_400 = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            timings.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--sha",
            "abc1234",
            "--api-endpoint",
            &endpoint_400,
            "--allow-dirty",
        ],
        project.path(),
    );
    h1.join().expect("server 400");
    assert_eq!(
        out_400.code, 10,
        "expected validation exit 10: {}",
        out_400.stderr
    );

    let (endpoint_413, _, h2) = serve(vec![MockResponse::json(
        413,
        r#"{"error":true,"message":"too many tests","code":"payload_too_large"}"#,
    )]);
    let out_413 = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            timings.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--sha",
            "abc1234",
            "--api-endpoint",
            &endpoint_413,
            "--allow-dirty",
        ],
        project.path(),
    );
    h2.join().expect("server 413");
    assert_eq!(
        out_413.code, 11,
        "expected payload-too-large exit 11: {}",
        out_413.stderr
    );
}

const TEST_COST_REPORT_BODY: &str = r#"{
  "data": {
    "git_sha": "abc1234",
    "uploaded_at": "2026-12-26T00:00:00Z",
    "summary": {
      "total_tests": 42,
      "total_duration_ms": 12345,
      "zero_reach_count": 2,
      "high_cost_low_protection_count": 5,
      "high_cost_low_protection_duration_ms": 4200,
      "high_cost_low_protection_duration_share": 0.3402,
      "mutation_data_available": true
    },
    "tests": [
      {
        "test_file": "src/slow.test.ts",
        "duration_ms": 2100,
        "duration_share": 0.1701,
        "test_count": 10,
        "reached_production_files_count": 3,
        "unique_production_files_count": 0,
        "observed_production_files_count": 3,
        "reached_production_functions_count": 5,
        "overlap_ratio": 1.0,
        "mutation_score": 0.2,
        "mutants_killed": 1,
        "mutants_survived": 4,
        "mutants_total": 5,
        "production_hits_reached": 0,
        "protection_basis": "reach_and_mutation",
        "protection_score": 18,
        "quadrant": "high_cost_low_protection",
        "reasons": ["High duration with 100% file overlap and 20% mutation score"]
      }
    ]
  },
  "meta": {
    "repo": "acme/web",
    "gitSha": "abc1234",
    "uploadedAt": "2026-12-26T00:00:00Z"
  }
}"#;

#[test]
fn test_cost_report_forwards_query_params_and_renders_json_and_human() {
    let project = create_test_project();
    let (endpoint, captured, handle) = serve(vec![
        MockResponse::json(200, TEST_COST_REPORT_BODY),
        MockResponse::json(200, TEST_COST_REPORT_BODY),
    ]);

    let json_out = run_cli(
        &[
            "coverage",
            "test-cost-report",
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--quadrant",
            "high_cost_low_protection",
            "--limit",
            "10",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
        ],
        project.path(),
    );
    assert_eq!(json_out.code, 0, "stderr: {}", json_out.stderr);
    let parsed = parse_json(&json_out);
    assert_eq!(parsed["data"]["summary"]["total_tests"], 42);
    assert_eq!(parsed["data"]["tests"][0]["test_file"], "src/slow.test.ts");

    let human_out = run_cli(
        &[
            "coverage",
            "test-cost-report",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "human",
        ],
        project.path(),
    );
    handle.join().expect("server thread");
    assert_eq!(human_out.code, 0, "stderr: {}", human_out.stderr);
    assert!(human_out.stdout.contains("Test Cost vs Protection"));
    assert!(human_out.stdout.contains("src/slow.test.ts"));
    assert!(human_out.stdout.contains("high_cost_low_protection"));
    assert!(
        human_out
            .stdout
            .contains("High duration with 100% file overlap and 20% mutation score")
    );

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].starts_with(
            "GET /v1/coverage/acme%2Fweb/test-cost-report?commitSha=abc1234&quadrant=high_cost_low_protection&limit=10 "
        ),
        "unexpected query request: {}",
        requests[0]
    );
    assert!(
        requests[1].starts_with("GET /v1/coverage/acme%2Fweb/test-cost-report "),
        "unexpected bare request: {}",
        requests[1]
    );
}

#[test]
fn test_cost_report_handles_404_cleanly() {
    let project = create_test_project();
    let (endpoint, _, handle) = serve(vec![MockResponse::json(
        404,
        r#"{"error":true,"message":"No test intelligence found for repo","code":"not_found"}"#,
    )]);

    let output = run_cli(
        &[
            "coverage",
            "test-cost-report",
            "--repo",
            "acme/web",
            "--api-endpoint",
            &endpoint,
            "--format",
            "json",
        ],
        project.path(),
    );
    handle.join().expect("server thread");
    assert_ne!(output.code, 0);
    assert!(
        output.stderr.contains("No test intelligence found")
            || output.stdout.contains("No test intelligence found")
            || output.stderr.contains("404")
            || output.stdout.contains("404"),
        "expected 404 error details, got stdout={} stderr={}",
        output.stdout,
        output.stderr
    );
}

#[test]
fn coverage_test_cost_subcommands_refuse_unread_gate_options() {
    let project = create_test_project();
    let out = run_cli(
        &[
            "coverage",
            "test-cost-report",
            "--repo",
            "acme/web",
            "--fail-on-issues",
        ],
        project.path(),
    );
    assert_eq!(
        out.code, 2,
        "expected invalid input exit 2, got stderr={}",
        out.stderr
    );
}

#[test]
fn upload_test_intelligence_warns_and_skips_unmatched_timings() {
    let project = create_test_project();
    let mixed = project.path().join("mixed-timings.json");
    std::fs::write(
        &mixed,
        r#"[
            { "testFile": "src/math.test.ts", "durationMs": 120.0, "testCount": 2 },
            { "testFile": "packages/other/missing.test.ts", "durationMs": 50.0, "testCount": 1 }
        ]"#,
    )
    .unwrap();

    let out = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            mixed.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--dry-run",
            "--format",
            "json",
        ],
        project.path(),
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(
        out.stderr.contains("skipped 1 timing entry"),
        "expected skipped warning on stderr, got: {}",
        out.stderr
    );
    let json = parse_json(&out);
    let tests = json["tests"].as_array().expect("tests array");
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["testFile"], "src/math.test.ts");
}

#[test]
fn upload_test_intelligence_rejects_all_unmatched_and_empty_timings() {
    let project = create_test_project();

    let all_unmatched = project.path().join("unmatched.json");
    std::fs::write(
        &all_unmatched,
        r#"[{ "testFile": "other/missing.test.ts", "durationMs": 50.0 }]"#,
    )
    .unwrap();
    let out_unmatched = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            all_unmatched.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--dry-run",
        ],
        project.path(),
    );
    assert_eq!(
        out_unmatched.code, 10,
        "expected validation exit 10 for all-unmatched timings, got stderr={}",
        out_unmatched.stderr
    );

    let empty = project.path().join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let out_empty = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            empty.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--dry-run",
        ],
        project.path(),
    );
    assert_eq!(
        out_empty.code, 10,
        "expected validation exit 10 for empty timings, got stderr={}",
        out_empty.stderr
    );
}

#[test]
fn upload_test_intelligence_warns_on_unresolved_junit_entries_and_incomplete_mutation_report() {
    let project = create_test_project();

    let mixed_junit = project.path().join("mixed.xml");
    std::fs::write(
        &mixed_junit,
        r#"<testsuites>
            <testsuite file="src/math.test.ts" tests="1" time="0.25">
                <testcase name="computes" time="0.25" />
            </testsuite>
            <testsuite name="unattributed" tests="1" time="0.10">
                <testcase classname="title only" name="drops" time="0.10" />
            </testsuite>
        </testsuites>"#,
    )
    .unwrap();

    let incomplete_mutation = project.path().join("incomplete-mutation.json");
    std::fs::write(
        &incomplete_mutation,
        r#"{"mutants":[{"status":"killed","killed_by":"src/math.test.ts::computes","killing_tests":["src/math.test.ts::computes"],"covering_tests":["src/math.test.ts::computes"],"kill_matrix_complete":false}]}"#,
    )
    .unwrap();

    let out = run_cli(
        &[
            "coverage",
            "upload-test-intelligence",
            "--timings",
            mixed_junit.to_str().unwrap(),
            "--mutation-report",
            incomplete_mutation.to_str().unwrap(),
            "--repo",
            "acme/web",
            "--commit-sha",
            "abc1234",
            "--dry-run",
            "--format",
            "json",
        ],
        project.path(),
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(
        out.stderr
            .contains("skipped 1 JUnit entry without a resolvable file path"),
        "expected unresolved JUnit warning, got stderr={}",
        out.stderr
    );
    assert!(
        out.stderr.contains("no complete kill-matrix records"),
        "expected incomplete mutation warning, got stderr={}",
        out.stderr
    );
    let json = parse_json(&out);
    let tests = json["tests"].as_array().expect("tests array");
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0]["testFile"], "src/math.test.ts");
    assert!(tests[0].get("mutantsTotal").is_none());
}
