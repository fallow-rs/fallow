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
    run_fallow_raw, run_fallow_raw_with_env, strip_volatile_fields,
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
fn duplication_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("duplication", FIXTURE, args));
}

#[test]
fn health_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("health", FIXTURE, args));
}

#[test]
fn security_writes_the_json_report() {
    assert_sidecar_matches(|args| run_fallow("security", FIXTURE, args));
}

/// A bare run fails on findings with human output, also without
/// `--fail-on-findings`. The file states the gates that this process enforced,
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
    assert_eq!(result.code, 1, "stderr: {}", result.stderr);
    assert_eq!(read(&file), result.stdout);
}

/// Only `fallow health` has a badge. The other commands fail with exit code
/// 2, so the file must not hold a report with another exit code.
#[test]
fn a_command_without_a_badge_writes_no_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    for (command, extra) in [
        ("dead-code", &[][..]),
        ("architecture", &[][..]),
        ("duplication", &[][..]),
        ("audit", &[][..]),
        ("audit", &["--brief"][..]),
    ] {
        let mut args: Vec<&str> = extra.to_vec();
        args.extend(["--format", "badge", "--json-file", arg(&file)]);
        let result = run_fallow(command, FIXTURE, &args);
        assert_eq!(result.code, 2, "{command} {extra:?}: {}", result.stderr);
        assert!(
            result.stderr.contains("badge format is"),
            "{command} {extra:?}: {}",
            result.stderr
        );
        assert!(!file.exists(), "{command} {extra:?} created the file");
    }
    let brief_no_sidecar = run_fallow("audit", FIXTURE, &["--brief", "--format", "badge"]);
    assert_eq!(
        brief_no_sidecar.code, 2,
        "audit --brief --format badge: {}",
        brief_no_sidecar.stderr
    );
    assert!(
        brief_no_sidecar.stderr.contains("badge format is"),
        "audit --brief --format badge: {}",
        brief_no_sidecar.stderr
    );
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

/// One of the two reports would be lost without a message.
#[test]
fn a_pull_request_file_with_the_path_of_a_report_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let root = fixture_path(FIXTURE);
    for option in ["--output-file", "--json-file"] {
        let result = run_fallow_raw_with_env(
            &["dead-code", "--root", arg(&root), option, arg(&file)],
            &[("FALLOW_PR_DECISION_FILE", arg(&file))],
        );
        assert_eq!(result.code, 2, "{option}: {}", result.stderr);
        assert!(
            result.stderr.contains("FALLOW_PR_DECISION_FILE")
                && result.stderr.contains("name the same file"),
            "{option}: {}",
            result.stderr
        );
        assert!(!file.exists(), "{option}");
    }
}

#[test]
fn rejected_on_a_command_without_a_json_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let root = fixture_path(FIXTURE);
    let result = run_fallow_raw(&[
        "project",
        "info",
        "--root",
        arg(&root),
        "--json-file",
        arg(&file),
    ]);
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
    for (command, trace, option) in [
        ("dead-code", ["--trace-file", "src/utils.ts"], "--json-file"),
        (
            "dead-code",
            ["--trace-file", "src/utils.ts"],
            "--sarif-file",
        ),
        ("duplication", ["--trace", "src/utils.ts:1"], "--json-file"),
    ] {
        let mut args = trace.to_vec();
        args.extend([option, arg(&file)]);
        let result = run_fallow(command, FIXTURE, &args);
        assert_eq!(result.code, 2, "{command}: {}", result.stderr);
        assert!(
            result.stderr.contains("A trace option replaces the report")
                && result.stderr.contains(option),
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

/// The JSON file is complete before the run writes its other output. A later
/// write that fails gives exit code 2, and the file must not say that the run
/// passed.
#[cfg(target_os = "linux")]
#[test]
fn the_json_file_has_the_exit_code_of_a_later_failed_write() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("report.json");
    let run = |args: &[&str], envs: &[(&str, &str)]| {
        let root = fixture_path(FIXTURE);
        let mut all = vec!["dead-code", "--root", arg(&root), "--report-only"];
        all.extend_from_slice(args);
        all.extend(["--json-file", arg(&file)]);
        run_fallow_raw_with_env(&all, envs)
    };

    let passed = run(&["--format", "json"], &[]);
    assert_eq!(passed.code, 0, "stderr: {}", passed.stderr);
    let mut expected = canonical(&read(&file));
    assert_eq!(expected["exit_code"], 0);
    expected["exit_code"] = 2.into();

    let details = ("FALLOW_PR_DETAILS_FILE", "/dev/full");
    for (args, envs) in [
        (&["--output-file", "/dev/full"][..], &[][..]),
        (&["--format", "pr-comment-github"], &[details]),
    ] {
        let failed = run(args, envs);
        assert_eq!(failed.code, 2, "{args:?}: {}", failed.stderr);
        assert_eq!(canonical(&read(&file)), expected, "{args:?}");
    }
}

/// The reader of a named pipe sees the end of the file when the last writer
/// closes it, so the run must open the pipe one time only.
#[cfg(unix)]
#[test]
fn a_named_pipe_gets_the_whole_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pipe = dir.path().join("pipe");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo: {made}");
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn({
        let pipe = pipe.clone();
        move || sender.send(read(&pipe))
    });
    let result = run_fallow("dead-code", FIXTURE, &["--json-file", arg(&pipe)]);
    assert!(result.code <= 1, "stderr: {}", result.stderr);
    let text = received
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the reader sees the end of the report");
    let report = canonical(&text);
    assert_eq!(report["kind"], "dead-code");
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

type BriefMutator = fn(&mut serde_json::Value);

fn assert_malformed_brief_rejected(
    dir: &Path,
    root: &str,
    base: &serde_json::Value,
    label: &str,
    edit: BriefMutator,
) {
    let mut value = base.clone();
    edit(&mut value);
    let path = dir.join(format!("{label}.json"));
    fs::write(&path, value.to_string()).unwrap();
    let out = run_fallow_raw(&[
        "report",
        "--from",
        arg(&path),
        "--root",
        root,
        "--format",
        "github-summary",
        "--quiet",
    ]);
    assert_eq!(
        out.code, 2,
        "{label}: expected exit 2, got {} (stderr: {})",
        out.code, out.stderr
    );
    assert!(out.stdout.is_empty(), "{label}: stdout must be empty");
}

const MALFORMED_BRIEF_CASES: &[(&str, BriefMutator)] = &[
    ("wrong-command", |v| {
        v["command"] = serde_json::json!("audit");
    }),
    ("wrong-kind", |v| {
        v["kind"] = serde_json::json!("audit");
    }),
    ("missing-triage", |v| {
        v.as_object_mut().unwrap().remove("triage");
    }),
    ("bad-verdict", |v| {
        v["verdict"] = serde_json::json!("bogus");
    }),
    ("legacy-bypass", |v| {
        v.as_object_mut().unwrap().remove("health");
        v["complexity"] = serde_json::json!({ "schema_version": 13 });
        v["command"] = serde_json::json!("bad");
    }),
    ("bad-triage-files", |v| {
        v["triage"]["files"] = serde_json::json!("not-a-number");
    }),
    ("empty-graph-facts", |v| {
        v["graph_facts"] = serde_json::json!({});
    }),
    ("missing-partition", |v| {
        v.as_object_mut().unwrap().remove("partition");
    }),
    ("contradictory-gates", |v| {
        v["verdict"] = serde_json::json!("fail");
        v["gate_outcomes"] = serde_json::json!({
            "audit-verdict": { "status": "pass", "enforced": true }
        });
    }),
];

#[test]
fn audit_brief_json_file_replays_through_report_from_and_rejects_malformed_envelopes() {
    let repo = audit_repo();
    let root = repo.path().to_str().unwrap().to_owned();
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = dir.path().join("brief.json");

    let run = run_fallow_raw(&[
        "audit",
        "--brief",
        "--root",
        root.as_str(),
        "--base",
        "HEAD~1",
        "--format",
        "json",
        "--json-file",
        arg(&saved),
        "--quiet",
        "--no-cache",
    ]);
    assert_eq!(run.code, 0, "stderr: {}", run.stderr);

    let saved_json: serde_json::Value = serde_json::from_str(&read(&saved)).expect("valid brief");
    assert_eq!(saved_json["kind"], "audit-brief");
    assert_eq!(saved_json["command"], "audit-brief");
    assert_eq!(saved_json["exit_code"], 0);
    assert!(saved_json.get("gate_outcomes").is_none());

    for &(label, edit) in MALFORMED_BRIEF_CASES {
        assert_malformed_brief_rejected(dir.path(), root.as_str(), &saved_json, label, edit);
    }

    // A passing verdict with non-zero exit_code (type-aware-require failure)
    // must never replay as a passing PR comment.
    let mut failed_exit = saved_json;
    failed_exit["verdict"] = serde_json::json!("pass");
    failed_exit["exit_code"] = serde_json::json!(1);
    let failed_exit_path = dir.path().join("failed-exit.json");
    fs::write(&failed_exit_path, failed_exit.to_string()).unwrap();
    let pr_comment = run_fallow_raw(&[
        "report",
        "--from",
        arg(&failed_exit_path),
        "--root",
        root.as_str(),
        "--format",
        "pr-comment-github",
        "--quiet",
    ]);
    assert_eq!(pr_comment.code, 0, "stderr: {}", pr_comment.stderr);
    assert!(
        pr_comment.stdout.contains("Quality gate failed"),
        "non-zero exit_code brief must fail PR comment gate: {}",
        pr_comment.stdout
    );
    assert!(
        pr_comment.stdout.contains("type-aware-require"),
        "non-zero exit_code brief must surface type-aware-require: {}",
        pr_comment.stdout
    );

    // Markdown remains unsupported for saved audit-brief envelopes, matching audit.
    let md = run_fallow_raw(&[
        "report",
        "--from",
        arg(&saved),
        "--root",
        root.as_str(),
        "--format",
        "markdown",
        "--quiet",
    ]);
    assert_eq!(md.code, 2, "stderr: {}", md.stderr);

    // Valid brief envelope replays through report --from with exit 0.
    let replay = run_fallow_raw(&[
        "report",
        "--from",
        arg(&saved),
        "--root",
        root.as_str(),
        "--format",
        "sarif",
        "--quiet",
    ]);
    assert_eq!(replay.code, 0, "stderr: {}", replay.stderr);
}
