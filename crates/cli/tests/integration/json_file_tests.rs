//! `--json-file <PATH>`: write the JSON report of the run to a file while
//! stdout keeps the `--format` output (#5764).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use crate::common::{
    CommandOutput, commit_all, copy_fixture, fixture_path, git, run_fallow, run_fallow_combined,
    run_fallow_raw, strip_volatile_fields,
};

const FIXTURE: &str = "basic-project";

fn canonical(text: &str) -> serde_json::Value {
    let mut value: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("not one JSON document: {error}\n{text}"));
    strip_volatile_fields(&mut value);
    value
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("the JSON file exists")
}

fn arg(path: &Path) -> &str {
    path.to_str().expect("UTF-8 path")
}

/// The file holds the document that `--format json` prints, and stdout and
/// the exit code stay those of the run without the option.
fn assert_sidecar_matches(run: impl Fn(&[&str]) -> CommandOutput) {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");

    let plain = run(&[]);
    let with_file = run(&["--json-file", arg(&file)]);
    let json = run(&["--format", "json"]);

    assert_eq!(with_file.code, plain.code, "stderr: {}", with_file.stderr);
    assert_eq!(with_file.stdout, plain.stdout, "stdout keeps --format");
    assert!(
        serde_json::from_str::<serde_json::Value>(&with_file.stdout).is_err(),
        "stdout is the human report, not JSON"
    );
    assert_eq!(canonical(&read(&file)), canonical(&json.stdout));
    assert!(
        with_file.stderr.contains("JSON report written to"),
        "stderr: {}",
        with_file.stderr
    );
}

#[test]
fn dead_code_writes_the_json_report_beside_the_human_report() {
    assert_sidecar_matches(|args| run_fallow("dead-code", FIXTURE, args));
}

#[test]
fn architecture_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("architecture", FIXTURE, args));
}

#[test]
fn dupes_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("dupes", FIXTURE, args));
}

#[test]
fn health_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("health", FIXTURE, args));
}

#[test]
fn security_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("security", FIXTURE, args));
}

#[test]
fn health_grouped_writes_the_grouped_json_report() {
    assert_sidecar_matches(|args| {
        let mut all = vec!["--group-by", "directory"];
        all.extend_from_slice(args);
        run_fallow("health", FIXTURE, &all)
    });
}

/// A bare run fails on findings with human output, also without
/// `--fail-on-issues`. The file states the gates that this process enforced,
/// so a reader of `gate_outcomes` gets the same verdict as the exit code.
#[test]
fn bare_run_file_states_the_gates_that_the_human_run_enforces() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let plain = run_fallow_combined(FIXTURE, &[]);
    let with_file = run_fallow_combined(FIXTURE, &["--json-file", arg(&file)]);
    assert_eq!(with_file.code, plain.code, "stderr: {}", with_file.stderr);
    assert_eq!(with_file.code, 1, "the fixture has error findings");
    assert_eq!(with_file.stdout, plain.stdout);

    let report = canonical(&read(&file));
    assert_eq!(report["kind"], "combined", "{report}");
    let gate = &report["gate_outcomes"]["error-severity-findings"];
    assert_eq!(gate["status"], "fail", "{report}");
    assert_eq!(gate["enforced"], true, "{report}");
}

/// With JSON on stdout the bare run exits 0 on findings, and the file says
/// the same as stdout.
#[test]
fn format_json_and_json_file_write_the_same_document() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow_combined(FIXTURE, &["--format", "json", "--json-file", arg(&file)]);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    assert_eq!(read(&file), result.stdout);
}

#[test]
fn pretty_styles_the_file_of_a_human_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--pretty", "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let contents = read(&file);
    assert!(contents.starts_with("{\n  \""), "{contents}");
}

/// `fallow report --from` refuses a lean document, so the file is always
/// the full document.
#[test]
fn lean_applies_to_stdout_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--format", "json", "--lean", "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let stdout: serde_json::Value = serde_json::from_str(&result.stdout).expect("stdout JSON");
    assert_eq!(stdout["profile"], "lean");
    let report = canonical(&read(&file));
    assert!(report.get("profile").is_none(), "{report}");

    let from = run_fallow_raw(&[
        "report",
        "--from",
        arg(&file),
        "--format",
        "markdown",
        "--quiet",
    ]);
    assert!(
        from.code <= 1,
        "report --from reads the file: {}",
        from.stderr
    );
}

#[test]
fn lean_with_human_output_stays_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow("dead-code", FIXTURE, &["--lean", "--json-file", arg(&file)]);
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
}

#[test]
fn quiet_hides_the_confirmation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--quiet", "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    assert!(!result.stderr.contains("JSON report written to"));
    canonical(&read(&file));
}

#[test]
fn output_file_and_json_file_write_two_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let report = dir.path().join("report.txt");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["-o", arg(&report), "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    assert!(result.stdout.is_empty());
    assert!(!read(&report).is_empty());
    canonical(&read(&file));
}

#[test]
fn same_path_as_output_file_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["-o", arg(&file), "--json-file", arg(&file)],
    );
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("name the same file"),
        "{}",
        result.stderr
    );
}

#[test]
fn rejected_on_a_command_without_a_json_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let root = fixture_path(FIXTURE);
    let result = run_fallow_raw(&["list", "--root", arg(&root), "--json-file", arg(&file)]);
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(result.stderr.contains("--json-file"), "{}", result.stderr);
    assert!(!file.exists());
}

/// The file cannot be created when its parent is a regular file. The run
/// stops before the analysis.
#[test]
fn a_file_that_cannot_be_created_exits_2() {
    let dir = tempfile::tempdir().expect("tempdir");
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "x").unwrap();
    let file = blocker.join("report.json");
    let result = run_fallow("dead-code", FIXTURE, &["--json-file", arg(&file)]);
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    // Unix refuses the path in the path check. Windows accepts it there and
    // fails when it creates the directory. Both stop before the analysis.
    assert!(
        result.stderr.contains("--json-file")
            && (result.stderr.contains("cannot be resolved")
                || result.stderr.contains("failed to create the directory")),
        "{}",
        result.stderr
    );
    assert!(
        result.stdout.is_empty(),
        "no analysis ran: {}",
        result.stdout
    );
}

/// A trace replaces the report of the command. The run stops before the
/// analysis and does not touch the file.
#[test]
fn a_trace_option_is_refused_before_the_file_is_touched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    fs::write(&file, "{\"old\": true}\n").unwrap();
    for (command, trace) in [
        ("dead-code", ["--trace-file", "src/utils.ts"]),
        ("dupes", ["--trace", "src/utils.ts:1"]),
    ] {
        let mut args = trace.to_vec();
        args.extend(["--json-file", arg(&file)]);
        let result = run_fallow(command, FIXTURE, &args);
        assert_eq!(result.code, 2, "{command}: {}", result.stderr);
        assert!(
            result.stderr.contains("A trace option replaces the report"),
            "{command}: {}",
            result.stderr
        );
    }
    assert_eq!(read(&file), "{\"old\": true}\n");
}

/// The file is opened before the analysis reads its inputs, so a file that
/// is also an input is refused.
#[test]
fn an_input_of_the_run_is_refused_as_the_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let baseline = dir.path().join("baseline.json");
    let saved = run_fallow(
        "dead-code",
        FIXTURE,
        &["--save-baseline", arg(&baseline), "--quiet"],
    );
    assert!(saved.code <= 1, "{}", saved.stderr);
    let before = read(&baseline);

    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--baseline", arg(&baseline), "--json-file", arg(&baseline)],
    );
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("is the same file as --baseline"),
        "{}",
        result.stderr
    );
    assert_eq!(read(&baseline), before, "the baseline stays intact");
}

/// `--summary` changes stdout only. The file is the full report.
#[test]
fn summary_changes_stdout_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "security",
        FIXTURE,
        &["--format", "json", "--summary", "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let full = run_fallow("security", FIXTURE, &["--format", "json"]);
    assert_eq!(canonical(&read(&file)), canonical(&full.stdout));
    assert_ne!(canonical(&result.stdout), canonical(&full.stdout));
}

/// A run ID exists for the file only, so stdout of a review format does not
/// change.
#[test]
fn review_format_stdout_gets_no_run_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--format", "review-github", "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    assert!(
        !result.stdout.contains("analysis_run_id"),
        "{}",
        result.stdout
    );
    let report: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    assert!(
        report["_meta"]["telemetry"]["analysis_run_id"].is_string(),
        "{report}"
    );
}

#[test]
fn sarif_file_and_json_file_write_both_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sarif = dir.path().join("report.sarif");
    let file = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--sarif-file", arg(&sarif), "--json-file", arg(&file)],
    );
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let sarif: serde_json::Value = serde_json::from_str(&read(&sarif)).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    let report = canonical(&read(&file));
    assert_eq!(
        report["request_outcomes"]["sarif-file"]["status"], "applied",
        "{report}"
    );
}

fn audit_repo() -> tempfile::TempDir {
    let tmp = copy_fixture(FIXTURE);
    let dir = tmp.path();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    fs::write(dir.join("src/added.ts"), "export const added = 1;\n").unwrap();
    commit_all(dir, "change");
    tmp
}

#[test]
fn audit_writes_the_json_report() {
    let repo = audit_repo();
    let root = repo.path().to_str().unwrap().to_owned();
    assert_sidecar_matches(|args| {
        let mut all = vec![
            "audit",
            "--root",
            root.as_str(),
            "--base",
            "HEAD~1",
            "--no-cache",
        ];
        all.extend_from_slice(args);
        run_fallow_raw(&all)
    });
}

#[test]
fn audit_brief_writes_the_brief_json() {
    let repo = audit_repo();
    let root = repo.path().to_str().unwrap().to_owned();
    assert_sidecar_matches(|args| {
        let mut all = vec![
            "audit",
            "--brief",
            "--root",
            root.as_str(),
            "--base",
            "HEAD~1",
            "--no-cache",
        ];
        all.extend_from_slice(args);
        run_fallow_raw(&all)
    });
}

/// `--quiet` shortens the human audit report. The file stays the complete
/// report, as `--format json --quiet` is.
#[test]
fn audit_quiet_keeps_the_complete_report_in_the_file() {
    let repo = audit_repo();
    let root = repo.path().to_str().unwrap().to_owned();
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let base = [
        "audit",
        "--root",
        root.as_str(),
        "--base",
        "HEAD~1",
        "--no-cache",
        "--quiet",
    ];
    let mut with_file = base.to_vec();
    with_file.extend(["--json-file", arg(&file)]);
    let result = run_fallow_raw(&with_file);
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let mut json = base.to_vec();
    json.extend(["--format", "json"]);
    let json = run_fallow_raw(&json);
    assert_eq!(canonical(&read(&file)), canonical(&json.stdout));
}

#[test]
fn audit_walkthrough_is_refused_before_the_analysis() {
    let repo = audit_repo();
    let root = repo.path().to_str().unwrap().to_owned();
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let result = run_fallow_raw(&[
        "audit",
        "--walkthrough-guide",
        "--root",
        root.as_str(),
        "--base",
        "HEAD~1",
        "--json-file",
        arg(&file),
    ]);
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result
            .stderr
            .contains("walkthrough views have no JSON analysis report"),
        "{}",
        result.stderr
    );
    assert!(!file.exists(), "the file is not created");
}
