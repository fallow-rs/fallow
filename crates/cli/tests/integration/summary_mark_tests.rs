#![allow(
    clippy::expect_used,
    reason = "integration tests use expect to keep fixture setup concise"
)]

//! The human summary line follows the gate result.
//!
//! A run whose findings are all at rule severity `warn` exits 0. Its summary
//! line shows a warning mark. Only a run that an `error` finding fails shows
//! the failure mark. The same holds for `dead-code`, `health`, `duplication`,
//! `audit` and the bare combined run.
//!
//! `--fail-on-findings` raises every `warn` finding to `error` in `dead-code`,
//! `health` and the bare run, for dead-code and complexity findings alike, so
//! such a run fails and shows the failure mark. `audit` keeps its own verdict
//! and ignores the flag.

use std::path::Path;

use crate::common::{CommandOutput, commit_all, git, parse_analysis, run_fallow_raw};

/// Cyclomatic 6: a finding above `maxCyclomatic: 5`, used from the entry.
const BRANCHY: &str = "export function branchy(x: number): number {
  let r = 0;
  if (x > 0) { r += 1; }
  if (x > 1) { r += 2; }
  if (x > 2) { r += 3; }
  if (x > 3) { r += 4; }
  if (x > 4) { r += 5; }
  return r;
}
export const unusedThing = 1;
";

const INDEX: &str = "import { branchy } from './lib';\nbranchy(1);\n";

const WARN_RULES: &str = r#"{
  "entry": ["src/index.ts"],
  "rules": {
    "unused-export": "warn",
    "high-cyclomatic-complexity": "warn",
    "high-cognitive-complexity": "warn",
    "high-crap-score": "warn"
  },
  "health": { "maxCyclomatic": 5, "maxCognitive": 50, "maxCrap": 1000 }
}
"#;

const ERROR_RULES: &str = r#"{
  "entry": ["src/index.ts"],
  "rules": {
    "unused-export": "error",
    "high-cyclomatic-complexity": "error",
    "high-cognitive-complexity": "warn",
    "high-crap-score": "warn"
  },
  "health": { "maxCyclomatic": 5, "maxCognitive": 50, "maxCrap": 1000 }
}
"#;

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write fixture file");
}

fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("fixture tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"summary-mark","private":true}"#,
    );
    write(root, ".fallowrc.json", config);
    write(root, "src/index.ts", INDEX);
    write(root, "src/lib.ts", BRANCHY);
    dir
}

/// Run a command in human format. `None` runs the bare combined command.
fn run_human(command: Option<&str>, root: &Path, extra: &[&str]) -> CommandOutput {
    let root = root.to_str().expect("utf-8 path");
    let mut args: Vec<&str> = command.into_iter().collect();
    args.extend_from_slice(&["--root", root]);
    args.extend_from_slice(extra);
    run_fallow_raw(&args)
}

/// The summary lines of a run: each stderr line that starts with a status
/// mark, with the elapsed time replaced so the snapshot is stable.
fn summary_lines(output: &CommandOutput) -> String {
    output
        .stderr
        .lines()
        .filter(|line| {
            line.starts_with('\u{2717}')
                || line.starts_with('\u{26a0}')
                || line.starts_with('\u{2713}')
        })
        .map(redact_elapsed)
        .collect::<Vec<_>>()
        .join("\n")
}

fn redact_elapsed(line: &str) -> String {
    match line.rfind(" (") {
        Some(index) if line.ends_with("s)") => format!("{} ([ELAPSED])", &line[..index]),
        _ => line.to_owned(),
    }
}

fn assert_exit(output: &CommandOutput, expected: i32) {
    assert_eq!(
        output.code, expected,
        "unexpected exit code\nstdout:\n{}\nstderr:\n{}",
        output.stdout, output.stderr
    );
}

#[test]
fn dead_code_warn_only_shows_warning_mark() {
    let dir = project(WARN_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &[]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_dead_code_warn", summary_lines(&output));
}

#[test]
fn dead_code_error_shows_failure_mark() {
    let dir = project(ERROR_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &[]);
    assert_exit(&output, 1);
    insta::assert_snapshot!("summary_mark_dead_code_error", summary_lines(&output));
}

#[test]
fn dead_code_summary_warn_only_shows_warning_mark() {
    let dir = project(WARN_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &["--summary"]);
    assert_exit(&output, 0);
    insta::assert_snapshot!(
        "summary_mark_dead_code_summary_warn",
        summary_lines(&output)
    );
}

#[test]
fn dead_code_fail_on_findings_promotes_warn_to_failure_mark() {
    let dir = project(WARN_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &["--fail-on-findings"]);
    assert_exit(&output, 1);
    insta::assert_snapshot!(
        "summary_mark_dead_code_fail_on_findings",
        summary_lines(&output)
    );
}

#[test]
fn health_warn_only_shows_warning_mark() {
    let dir = project(WARN_RULES);
    let output = run_human(Some("health"), dir.path(), &[]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_health_warn", summary_lines(&output));
}

#[test]
fn health_error_shows_failure_mark() {
    let dir = project(ERROR_RULES);
    let output = run_human(Some("health"), dir.path(), &[]);
    assert_exit(&output, 1);
    insta::assert_snapshot!("summary_mark_health_error", summary_lines(&output));
}

#[test]
fn health_report_only_shows_warning_mark() {
    let dir = project(ERROR_RULES);
    let output = run_human(Some("health"), dir.path(), &["--report-only"]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_health_report_only", summary_lines(&output));
}

#[test]
fn combined_warn_only_shows_warning_marks() {
    let dir = project(WARN_RULES);
    let output = run_human(None, dir.path(), &[]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_combined_warn", summary_lines(&output));
}

#[test]
fn combined_error_shows_failure_marks() {
    let dir = project(ERROR_RULES);
    let output = run_human(None, dir.path(), &[]);
    assert_exit(&output, 1);
    insta::assert_snapshot!("summary_mark_combined_error", summary_lines(&output));
}

/// Two copies of the same function: one clone group at these settings.
const CLONE: &str = "export function copyA(items: number[]): number {
  let total = 0;
  for (const item of items) {
    if (item > 10) { total += item * 2; } else { total += item; }
  }
  return total;
}
";

const CLONE_CONFIG: &str = r#"{
  "entry": ["src/index.ts"],
  "duplication": { "minTokens": 10, "minLines": 2 },
  "rules": { "unused-export": "warn" }
}
"#;

fn clone_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("fixture tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"summary-mark","private":true}"#,
    );
    write(root, ".fallowrc.json", CLONE_CONFIG);
    write(
        root,
        "src/index.ts",
        "import { copyA } from './a';\nimport { copyB } from './b';\ncopyA([1]);\ncopyB([2]);\n",
    );
    write(root, "src/a.ts", CLONE);
    write(root, "src/b.ts", &CLONE.replace("copyA", "copyB"));
    dir
}

#[test]
fn duplication_without_threshold_shows_warning_mark() {
    let dir = clone_project();
    let output = run_human(Some("duplication"), dir.path(), &[]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_duplication_warn", summary_lines(&output));
}

#[test]
fn duplication_summary_without_threshold_shows_warning_mark() {
    let dir = clone_project();
    let output = run_human(Some("duplication"), dir.path(), &["--summary"]);
    assert_exit(&output, 0);
    insta::assert_snapshot!(
        "summary_mark_duplication_summary_warn",
        summary_lines(&output)
    );
}

#[test]
fn duplication_over_threshold_shows_failure_mark() {
    let dir = clone_project();
    let output = run_human(Some("duplication"), dir.path(), &["--threshold", "1"]);
    assert_exit(&output, 1);
    insta::assert_snapshot!("summary_mark_duplication_threshold", summary_lines(&output));
}

#[test]
fn combined_duplication_section_shows_warning_mark() {
    let dir = clone_project();
    let output = run_human(None, dir.path(), &["--only-analyses", "duplication"]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_combined_duplication", summary_lines(&output));
}

#[test]
fn health_fail_on_findings_raises_warn_findings() {
    let dir = project(WARN_RULES);
    let output = run_human(Some("health"), dir.path(), &["--fail-on-findings"]);
    assert_exit(&output, 1);
    insta::assert_snapshot!(
        "summary_mark_health_fail_on_findings",
        summary_lines(&output)
    );

    let output = run_human(
        Some("health"),
        dir.path(),
        &["--fail-on-findings", "--format", "json", "--quiet"],
    );
    assert_exit(&output, 1);
    let json = parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings");
    assert!(!findings.is_empty(), "the fixture must have a finding");
    assert!(
        findings
            .iter()
            .all(|finding| finding["effective_severity"] == "error"),
        "--fail-on-findings raises every warn finding to error: {findings:?}"
    );
}

#[test]
fn combined_fail_on_findings_raises_warn_complexity_findings() {
    let dir = project(WARN_RULES);
    let output = run_human(None, dir.path(), &["--fail-on-findings"]);
    assert_exit(&output, 1);
    insta::assert_snapshot!(
        "summary_mark_combined_fail_on_findings",
        summary_lines(&output)
    );
}

/// A git repository whose `main` commit is empty and whose worktree adds the
/// warn-only fixture, so the audit sees every finding as introduced.
fn audit_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("audit tempdir");
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(
        root,
        "package.json",
        r#"{"name":"summary-mark","private":true}"#,
    );
    write(root, ".fallowrc.json", WARN_RULES);
    write(root, "src/index.ts", "export const entry = true;\n");
    commit_all(root, "base");
    write(root, "src/index.ts", INDEX);
    write(root, "src/lib.ts", BRANCHY);
    dir
}

#[test]
fn grouped_human_summaries_omit_the_individual_rows() {
    let dir = project(WARN_RULES);
    for command in ["dead-code", "architecture", "duplication", "health"] {
        let regular = run_human(Some(command), dir.path(), &["--summary", "--quiet"]);
        let grouped = run_human(
            Some(command),
            dir.path(),
            &["--summary", "--quiet", "--group-by", "directory"],
        );
        assert!(
            grouped.stdout.starts_with(&regular.stdout),
            "{command}: {}",
            grouped.stdout
        );
        if matches!(command, "dead-code" | "health") {
            assert!(
                grouped.stdout.contains("src: "),
                "{command}: {}",
                grouped.stdout
            );
        }
        assert!(!grouped.stdout.contains("src/lib.ts"), "{command}");
    }
}

#[test]
fn human_summaries_omit_flags_and_audit_details() {
    let dir = audit_project();
    let root = dir.path();
    write(
        root,
        "src/flags.ts",
        "if (process.env.FEATURE_ALPHA) { console.log(1); }\n",
    );
    let flags = run_human(
        Some("flags"),
        root,
        &["--summary", "--retirement", "--flag-age", "off"],
    );
    assert_exit(&flags, 0);
    let text = format!("{}{}", flags.stdout, flags.stderr);
    assert!(text.contains("Feature flags: 1"), "{text}");
    assert!(!text.contains("FEATURE_ALPHA"), "{text}");
    assert!(text.contains("Retirement candidates:"), "{text}");
    let audit = run_human(
        Some("audit"),
        root,
        &["--base", "main", "--fail-on-findings", "--summary"],
    );
    assert_exit(&audit, 1);
    let text = format!("{}{}", audit.stdout, audit.stderr);
    assert!(
        text.contains("Audit fail")
            && text.contains("dead code")
            && text.contains("complexity")
            && text.contains("introduced"),
        "{text}"
    );
    assert!(!text.contains("src/lib.ts"), "{text}");
}

#[test]
fn audit_warn_verdict_shows_warning_mark() {
    let dir = audit_project();
    let output = run_human(Some("audit"), dir.path(), &["--base", "main"]);
    assert_exit(&output, 0);
    insta::assert_snapshot!("summary_mark_audit_warn", summary_lines(&output));
}

/// The sections keep their warning marks when the audit verdict fails.
#[test]
fn audit_fails_on_counted_warnings_with_fail_on_findings() {
    let dir = audit_project();
    let output = run_human(
        Some("audit"),
        dir.path(),
        &["--base", "main", "--fail-on-findings"],
    );
    assert_exit(&output, 1);
    insta::assert_snapshot!(
        "summary_mark_audit_fail_on_findings",
        summary_lines(&output)
    );
}

/// The hint that follows the status line of a dead-code run that passes with
/// findings.
const WARN_ONLY_HINT: &str =
    "By default, warnings do not change the exit code. Set a rule to `error` to fail on it.";

fn hint_count(output: &CommandOutput) -> usize {
    output.stderr.matches(WARN_ONLY_HINT).count() + output.stdout.matches(WARN_ONLY_HINT).count()
}

#[test]
fn dead_code_warn_only_states_that_warnings_do_not_fail_the_run() {
    let dir = project(WARN_RULES);
    for extra in [&[][..], &["--summary"], &["--group-by", "directory"]] {
        let output = run_human(Some("dead-code"), dir.path(), extra);
        assert_exit(&output, 0);
        assert_eq!(
            output.stderr.matches(WARN_ONLY_HINT).count(),
            1,
            "{extra:?} stderr:\n{}",
            output.stderr
        );
        assert!(!output.stdout.contains(WARN_ONLY_HINT), "{extra:?}");
    }
}

#[test]
fn failing_and_clean_dead_code_runs_have_no_warning_hint() {
    let dir = project(ERROR_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &[]);
    assert_exit(&output, 1);
    assert_eq!(hint_count(&output), 0, "stderr:\n{}", output.stderr);

    let dir = project(WARN_RULES);
    let output = run_human(Some("dead-code"), dir.path(), &["--fail-on-findings"]);
    assert_exit(&output, 1);
    assert_eq!(hint_count(&output), 0, "stderr:\n{}", output.stderr);

    let dir =
        project(&WARN_RULES.replace(r#""unused-export": "warn""#, r#""unused-export": "off""#));
    let output = run_human(Some("dead-code"), dir.path(), &[]);
    assert_exit(&output, 0);
    assert_eq!(hint_count(&output), 0, "stderr:\n{}", output.stderr);
}

#[test]
fn machine_formats_and_quiet_runs_have_no_warning_hint() {
    let dir = project(WARN_RULES);
    for format in [
        "json",
        "sarif",
        "compact",
        "markdown",
        "codeclimate",
        "pr-comment-github",
        "review-github",
    ] {
        let output = run_human(Some("dead-code"), dir.path(), &["--format", format]);
        assert_exit(&output, 0);
        assert_eq!(
            hint_count(&output),
            0,
            "{format} stderr:\n{}",
            output.stderr
        );
    }

    let output = run_human(Some("dead-code"), dir.path(), &["--quiet"]);
    assert_exit(&output, 0);
    assert_eq!(hint_count(&output), 0, "stderr:\n{}", output.stderr);
}

/// Dead-code findings at `warn` and a complexity finding at `error`: the bare
/// run fails on health, so no line may say that the run does not fail.
#[test]
fn combined_run_that_fails_on_health_does_not_say_that_the_run_passes() {
    let config = ERROR_RULES.replace(r#""unused-export": "error""#, r#""unused-export": "warn""#);
    let dir = project(&config);
    let output = run_human(None, dir.path(), &[]);
    assert_exit(&output, 1);
    assert_eq!(
        output.stderr.matches(WARN_ONLY_HINT).count(),
        1,
        "stderr:\n{}",
        output.stderr
    );
    assert!(
        !output.stderr.contains("do not fail the run"),
        "stderr:\n{}",
        output.stderr
    );
}
