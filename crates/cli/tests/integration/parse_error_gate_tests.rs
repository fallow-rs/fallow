//! The opt-in `parse-error` gate (issue #2727).
//!
//! A file the parser rejects keeps its `source-parse-degraded` diagnostic on
//! every run. With `--fail-on-parse-error` or the `failOnParseError` config
//! key, the same file also fails the run and is named in
//! `gate_outcomes["parse-error"]`. Without either, the exit code and the
//! envelope do not change.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{CommandOutput, commit_all, git, parse_json, run_fallow_raw};
use serde_json::Value;
use tempfile::TempDir;

/// Invalid JSX from the finding: two sibling elements in one expression
/// container. The parser stops in this file.
const BROKEN_TSX: &str = r"import { usedOnlyByBroken } from './helper';

export function Broken({ show }: { show: boolean }) {
  return (
    <div>
      {show && (
        <span>one</span>
        <span>two</span>
      )}
      <p>{usedOnlyByBroken()}</p>
    </div>
  );
}
";

/// A project with one file the parser rejects. `unused-files` is `warn`, so the
/// file the broken import hides does not fail the run by itself: only the
/// parse-error gate can decide the exit code.
fn broken_project(config: &str) -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"parse-gate-fx","version":"1.0.0","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { Broken } from './Broken';\nconsole.log(Broken);\n",
    )
    .expect("entry");
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedOnlyByBroken(): number {\n  return 42;\n}\n",
    )
    .expect("helper");
    std::fs::write(root.join("src/Broken.tsx"), BROKEN_TSX).expect("broken file");
    std::fs::write(root.join(".fallowrc.json"), config).expect("config");
    dir
}

const WARN_UNUSED_FILES: &str = r#"{"rules":{"unused-file":"warn"}}"#;
const ARMED_BY_CONFIG: &str = r#"{"rules":{"unused-file":"warn"},"failOnParseError":true}"#;

fn root_arg(dir: &TempDir) -> &str {
    dir.path().to_str().expect("temp path is UTF-8")
}

/// Run a command as JSON with `--quiet`. `command` is empty for the bare run.
fn run_json(dir: &TempDir, command: &str, extra: &[&str]) -> (CommandOutput, Value) {
    let mut args: Vec<&str> = Vec::new();
    if !command.is_empty() {
        args.push(command);
    }
    args.extend([
        "--root",
        root_arg(dir),
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output, json)
}

fn assert_names_the_broken_file(entry: &Value) {
    assert_eq!(entry["status"], "fail", "entry: {entry}");
    assert_eq!(entry["enforced"], true, "entry: {entry}");
    assert_eq!(entry["observed"], 1.0, "entry: {entry}");
    assert_eq!(
        entry["files"],
        serde_json::json!([{ "path": "src/Broken.tsx", "error_count": 1, "panicked": true }]),
        "entry: {entry}"
    );
}

const COMMANDS: [&str; 5] = ["dead-code", "architecture", "health", "duplication", ""];

#[test]
fn an_unarmed_run_keeps_its_exit_code_and_envelope() {
    let project = broken_project(WARN_UNUSED_FILES);
    for command in COMMANDS {
        let (output, json) = run_json(&project, command, &[]);
        assert_eq!(output.code, 0, "`{command}` stderr: {}", output.stderr);
        assert!(
            json["gate_outcomes"].get("parse-error").is_none(),
            "`{command}` publishes no parse-error entry: {}",
            json["gate_outcomes"]
        );
        let kinds: Vec<&str> = json["workspace_diagnostics"]
            .as_array()
            .expect("diagnostics array")
            .iter()
            .filter_map(|diagnostic| diagnostic["kind"].as_str())
            .collect();
        assert!(
            kinds.contains(&"source-parse-degraded"),
            "`{command}` keeps the diagnostic: {kinds:?}"
        );
    }
}

#[test]
fn the_flag_fails_every_command_and_names_the_file() {
    let project = broken_project(WARN_UNUSED_FILES);
    for command in COMMANDS {
        let (output, json) = run_json(&project, command, &["--fail-on-parse-error"]);
        assert_eq!(output.code, 1, "`{command}` stderr: {}", output.stderr);
        assert_names_the_broken_file(&json["gate_outcomes"]["parse-error"]);
    }
}

#[test]
fn the_config_key_arms_the_same_gate() {
    let project = broken_project(ARMED_BY_CONFIG);
    for command in COMMANDS {
        let (output, json) = run_json(&project, command, &[]);
        assert_eq!(output.code, 1, "`{command}` stderr: {}", output.stderr);
        assert_names_the_broken_file(&json["gate_outcomes"]["parse-error"]);
    }
}

#[test]
fn an_armed_gate_passes_when_every_file_parses() {
    let project = broken_project(ARMED_BY_CONFIG);
    let fixed = BROKEN_TSX.replace(
        "<span>one</span>\n        <span>two</span>",
        "<>\n          <span>one</span>\n          <span>two</span>\n        </>",
    );
    assert_ne!(
        fixed, BROKEN_TSX,
        "the fix wraps the siblings in a fragment"
    );
    std::fs::write(project.path().join("src/Broken.tsx"), fixed).expect("fixed file");
    for command in COMMANDS {
        let (output, json) = run_json(&project, command, &[]);
        assert_eq!(output.code, 0, "`{command}` stderr: {}", output.stderr);
        assert_eq!(
            json["gate_outcomes"]["parse-error"],
            serde_json::json!({ "status": "pass", "enforced": true, "observed": 0.0 }),
            "`{command}`"
        );
    }
}

const IGNORED_BY_FINDINGS: &str =
    r#"{"rules":{"unused-file":"warn"},"ignoreFindings":["src/Broken*"]}"#;

/// A file that `ignoreFindings` covers is broken on purpose, for example a
/// syntax-error test fixture. The armed gate does not count it, the envelope
/// does not report it, and the pattern counts as matched.
#[test]
fn ignore_findings_takes_a_covered_file_out_of_the_gate() {
    let project = broken_project(IGNORED_BY_FINDINGS);
    for command in COMMANDS {
        let (output, json) = run_json(&project, command, &["--fail-on-parse-error"]);
        assert_eq!(output.code, 0, "`{command}` stderr: {}", output.stderr);
        assert_eq!(
            json["gate_outcomes"]["parse-error"]["status"], "pass",
            "`{command}`: {}",
            json["gate_outcomes"]
        );
        let kinds: Vec<&str> =
            json["workspace_diagnostics"]
                .as_array()
                .map_or_default(|diagnostics| {
                    diagnostics
                        .iter()
                        .filter_map(|diagnostic| diagnostic["kind"].as_str())
                        .collect()
                });
        assert!(
            !kinds.contains(&"source-parse-degraded"),
            "`{command}` reports no covered file: {kinds:?}"
        );
        if command == "dead-code" {
            assert!(
                !kinds.contains(&"ignore-findings-pattern-unmatched"),
                "the pattern covers the broken file: {kinds:?}"
            );
        }
    }
}

#[test]
fn health_report_only_publishes_the_verdict_and_does_not_fail() {
    let project = broken_project(ARMED_BY_CONFIG);
    let (output, json) = run_json(&project, "health", &["--report-only"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let entry = &json["gate_outcomes"]["parse-error"];
    assert_eq!(entry["status"], "fail", "entry: {entry}");
    assert_eq!(entry["enforced"], false, "entry: {entry}");
}

#[test]
fn audit_applies_the_gate_over_the_whole_run() {
    let project = broken_project(WARN_UNUSED_FILES);
    let root = project.path();
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-q", "-b", "change"]);
    std::fs::write(root.join("src/extra.ts"), "export const extra = 1;\n").expect("change");
    commit_all(root, "change");

    let (unarmed, unarmed_json) = run_json(&project, "audit", &["--base", "main"]);
    assert_eq!(unarmed.code, 0, "stderr: {}", unarmed.stderr);
    assert!(unarmed_json["gate_outcomes"].get("parse-error").is_none());

    let (armed, armed_json) = run_json(
        &project,
        "audit",
        &[
            "--base",
            "main",
            "--fail-on-parse-error",
            "--no-findings-gate",
        ],
    );
    assert_eq!(armed.code, 1, "stderr: {}", armed.stderr);
    assert_names_the_broken_file(&armed_json["gate_outcomes"]["parse-error"]);
    assert_eq!(
        armed_json["gate_outcomes"]["audit-verdict"]["enforced"],
        false
    );
    let human = run_fallow_raw(&[
        "audit",
        "--root",
        root_arg(&project),
        "--base",
        "main",
        "--fail-on-parse-error",
        "--no-findings-gate",
        "--format",
        "human",
    ]);
    assert_eq!(human.code, 1, "stderr: {}", human.stderr);
}

#[test]
fn the_human_run_names_each_file_and_the_parser_outcome() {
    let project = broken_project(WARN_UNUSED_FILES);
    for command in COMMANDS {
        let mut args: Vec<&str> = Vec::new();
        if !command.is_empty() {
            args.push(command);
        }
        args.extend([
            "--root",
            root_arg(&project),
            "--no-cache",
            "--fail-on-parse-error",
        ]);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 1, "`{command}` stderr: {}", output.stderr);
        assert!(
            output.stderr.contains(
                "Parse-error gate failed: fallow could not parse 1 file cleanly.\n  src/Broken.tsx: 1 parser error, the parser stopped"
            ),
            "`{command}` stderr: {}",
            output.stderr
        );
    }
}

#[test]
fn the_health_body_names_the_degraded_file_without_the_gate() {
    let project = broken_project(WARN_UNUSED_FILES);
    let output = run_fallow_raw(&[
        "health",
        "--root",
        root_arg(&project),
        "--no-cache",
        "--score",
    ]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let score = output
        .stdout
        .find("Health score:")
        .expect("the score is shown");
    let note = output
        .stdout
        .find("Parse errors: fallow could not fully parse 1 file.")
        .expect("the body names the parse errors");
    assert!(
        score < note,
        "the note follows the score: {}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("    src/Broken.tsx: 1 parser error, the parser stopped"),
        "stdout: {}",
        output.stdout
    );
}

#[test]
fn the_ci_comment_names_the_file_in_the_gate_summary() {
    let project = broken_project(WARN_UNUSED_FILES);
    let output = run_fallow_raw(&[
        "dead-code",
        "--root",
        root_arg(&project),
        "--no-cache",
        "--quiet",
        "--fail-on-parse-error",
        "--format",
        "pr-comment-github",
    ]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert!(
        output
            .stdout
            .contains("failed parse-error (src/Broken.tsx: 1 parser error, the parser stopped)"),
        "stdout: {}",
        output.stdout
    );
}

/// The rejection names every command that runs the gate.
#[test]
fn a_rejection_names_every_gated_command() {
    let project = broken_project(WARN_UNUSED_FILES);
    let (output, json) = run_json(&project, "flags", &["--fail-on-parse-error"]);
    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    let message = json["message"].as_str().unwrap_or_default();
    for command in [
        "dead-code",
        "architecture",
        "duplication",
        "health",
        "audit",
        "bare run",
    ] {
        assert!(message.contains(command), "{command}: {message}");
    }
}

const COPIED_FUNCTION: &str = "export function normalise(values: Array<string>, limit: number) {
  const seen = new Set<string>();
  const result: Array<string> = [];
  for (const value of values) {
    const trimmed = value.trim().toLowerCase();
    if (trimmed === '' || seen.has(trimmed)) continue;
    seen.add(trimmed);
    result.push(trimmed);
    if (result.length >= limit) break;
  }
  return result;
}
";

/// A branch that adds a copy of a function of `main`, then `tail`, in
/// `src/copy.ts` (issue #7876).
fn cloned_branch(config: &str, tail: &str) -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    for (path, content) in [
        (
            "package.json",
            r#"{"name":"clone-gate-fx","private":true,"type":"module","main":"src/index.ts"}"#,
        ),
        (".fallowrc.json", config),
        ("src/helper.ts", COPIED_FUNCTION),
        ("src/index.ts", "export { normalise } from './helper.ts';\n"),
    ] {
        std::fs::write(root.join(path), content).expect("fixture file");
    }
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-q", "-b", "change"]);
    let copy = COPIED_FUNCTION.replace("normalise", "normaliseCopy");
    std::fs::write(root.join("src/copy.ts"), format!("{copy}{tail}")).expect("copy");
    std::fs::write(
        root.join("src/index.ts"),
        "export { normalise } from './helper.ts';\nexport { normaliseCopy } from './copy.ts';\n",
    )
    .expect("index");
    commit_all(root, "change");
    dir
}

const CLONE_IS_ERROR: &str =
    r#"{"rules":{"code-duplication":"error","introduced-clone-group":"error"}}"#;
const CLONE_IS_ERROR_ARMED: &str = r#"{"rules":{"code-duplication":"error","introduced-clone-group":"error"},"failOnParseError":true}"#;
const SYNTAX_ERROR: &str = "\nexport const broken = {\n";

/// Each run in which only the duplication analysis can see the broken file.
const DUPLICATION_RUNS: [&[&str]; 3] = [
    &["audit", "--base", "main", "--only-analyses", "duplication"],
    &["duplication"],
    &["", "--only-analyses", "duplication"],
];

#[test]
fn a_parse_error_hides_a_clone_unless_the_gate_is_armed() {
    let intact = cloned_branch(CLONE_IS_ERROR, "");
    let broken = cloned_branch(CLONE_IS_ERROR, SYNTAX_ERROR);
    let armed_by_config = cloned_branch(CLONE_IS_ERROR_ARMED, SYNTAX_ERROR);
    let armed_and_intact = cloned_branch(r#"{"failOnParseError":true}"#, "");
    for args in DUPLICATION_RUNS {
        let run = |project: &TempDir, extra: &[&str]| {
            run_json(project, args[0], &[&args[1..], extra].concat())
        };
        let (output, json) = run(&intact, &[]);
        assert_eq!(output.code, 1, "{args:?} stderr: {}", output.stderr);
        assert!(
            json["gate_outcomes"].get("parse-error").is_none(),
            "{args:?}: {}",
            json["gate_outcomes"]
        );

        let (output, json) = run(&broken, &[]);
        assert_eq!(output.code, 0, "{args:?} stderr: {}", output.stderr);
        assert!(
            json["gate_outcomes"].get("parse-error").is_none(),
            "{args:?}: {}",
            json["gate_outcomes"]
        );
        assert!(
            json["workspace_diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .any(|entry| entry["kind"] == "source-parse-degraded"
                    && entry["path"] == "src/copy.ts"),
            "{args:?}: {}",
            json["workspace_diagnostics"]
        );

        for (project, extra) in [
            (&broken, &["--fail-on-parse-error"][..]),
            (&armed_by_config, &[]),
        ] {
            let (output, json) = run(project, extra);
            assert_eq!(output.code, 1, "{args:?} stderr: {}", output.stderr);
            assert_eq!(
                json["gate_outcomes"]["parse-error"],
                serde_json::json!({
                    "status": "fail",
                    "enforced": true,
                    "observed": 1.0,
                    "files": [{ "path": "src/copy.ts", "error_count": 1, "panicked": true }],
                }),
                "{args:?}"
            );
            assert_eq!(
                output
                    .stderr
                    .matches("Parse-error gate failed: fallow could not parse 1 file cleanly.")
                    .count(),
                1,
                "{args:?} stderr: {}",
                output.stderr
            );
        }

        let (output, json) = run(&armed_and_intact, &["--no-findings-gate"]);
        assert_eq!(output.code, 0, "{args:?} stderr: {}", output.stderr);
        assert_eq!(
            json["gate_outcomes"]["parse-error"]["status"], "pass",
            "{args:?}: {}",
            json["gate_outcomes"]
        );
    }
}

/// Duplication can walk files that the other analyses leave out. The gate of
/// the whole run counts them too.
#[test]
fn a_file_that_only_duplication_reads_counts_for_the_whole_run() {
    let project = broken_project(WARN_UNUSED_FILES);
    let root = project.path();
    std::fs::write(root.join("src/Broken.tsx"), "export const Broken = 1;\n").expect("fixed");
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-q", "-b", "change"]);
    std::fs::write(root.join("vite.config.ts"), "const = 1;\n").expect("broken config");
    commit_all(root, "change");
    for args in [&["audit", "--base", "main"][..], &[""]] {
        let extra = [
            &args[1..],
            &[
                "--production-dead-code",
                "--production-health",
                "--fail-on-parse-error",
            ],
        ]
        .concat();
        let (output, json) = run_json(&project, args[0], &extra);
        assert_eq!(output.code, 1, "{args:?} stderr: {}", output.stderr);
        assert_eq!(
            json["gate_outcomes"]["parse-error"]["files"][0]["path"], "vite.config.ts",
            "{args:?}: {}",
            json["gate_outcomes"]
        );
    }
}

#[test]
fn a_failed_gate_replaces_the_clean_duplication_status_line() {
    let project = broken_project(WARN_UNUSED_FILES);
    // The bare run states the parse error in its dead-code section.
    for command in [&["duplication"][..], &[]] {
        for extra in [&[][..], &["--summary"], &["--group-by", "directory"]] {
            let args = [
                command,
                &[
                    "--root",
                    root_arg(&project),
                    "--no-cache",
                    "--fail-on-parse-error",
                ],
                extra,
            ]
            .concat();
            let output = run_fallow_raw(&args);
            assert_eq!(output.code, 1, "{args:?} stderr: {}", output.stderr);
            assert!(
                output
                    .stderr
                    .contains("0 clone groups, parse-error gate failed: 1 file did not parse"),
                "{args:?} stderr: {}",
                output.stderr
            );
            assert!(
                !output.stderr.contains("No code duplication found"),
                "{args:?} stderr: {}",
                output.stderr
            );
        }
    }
}

#[test]
fn security_rejects_the_flag() {
    let project = broken_project(WARN_UNUSED_FILES);
    let output = run_fallow_raw(&[
        "security",
        "--root",
        root_arg(&project),
        "--fail-on-parse-error",
    ]);
    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    assert!(
        output.stderr.contains("--fail-on-parse-error")
            || output.stdout.contains("--fail-on-parse-error"),
        "stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
}

/// `--ci` implies `--quiet`, and a CI log must still say why the run failed.
#[test]
fn a_quiet_or_ci_run_still_names_the_files_on_stderr() {
    let project = broken_project(WARN_UNUSED_FILES);
    for extra in [&["--quiet"][..], &["--ci"][..]] {
        for command in COMMANDS {
            let mut args: Vec<&str> = Vec::new();
            if !command.is_empty() {
                args.push(command);
            }
            args.extend([
                "--root",
                root_arg(&project),
                "--no-cache",
                "--fail-on-parse-error",
            ]);
            args.extend_from_slice(extra);
            let output = run_fallow_raw(&args);
            assert_eq!(output.code, 1, "`{command}` {extra:?}: {}", output.stderr);
            assert!(
                output.stderr.contains(
                    "Parse-error gate failed: fallow could not parse 1 file cleanly.\n  src/Broken.tsx: 1 parser error, the parser stopped"
                ),
                "`{command}` {extra:?} stderr: {}",
                output.stderr
            );
        }
    }
}

/// A command the gate cannot apply to rejects the flag instead of ignoring it.
#[test]
fn commands_without_the_gate_reject_the_flag() {
    let project = broken_project(WARN_UNUSED_FILES);
    let root = root_arg(&project);
    for args in [
        vec!["fix", "--dry-run", "--root", root, "--fail-on-parse-error"],
        vec!["flags", "--root", root, "--fail-on-parse-error"],
    ] {
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 2, "{args:?} stderr: {}", output.stderr);
        assert!(
            output.stderr.contains("--fail-on-parse-error")
                || output.stdout.contains("--fail-on-parse-error"),
            "{args:?} stdout: {}\nstderr: {}",
            output.stdout,
            output.stderr
        );
    }
}

/// With no finding and a failed parse-error gate, the final status line must
/// not claim a clean run.
#[test]
fn a_failed_gate_replaces_the_clean_status_line() {
    let project = broken_project(r#"{"rules":{"unused-file":"off"}}"#);
    for command in ["dead-code", ""] {
        let mut args: Vec<&str> = Vec::new();
        if !command.is_empty() {
            args.push(command);
        }
        args.extend([
            "--root",
            root_arg(&project),
            "--no-cache",
            "--fail-on-parse-error",
        ]);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 1, "`{command}` stderr: {}", output.stderr);
        assert!(
            !output.stderr.contains("No findings found"),
            "`{command}` stderr: {}",
            output.stderr
        );
        assert!(
            output
                .stderr
                .contains("0 findings, parse-error gate failed: 1 file did not parse"),
            "`{command}` stderr: {}",
            output.stderr
        );
    }
}

#[test]
fn a_failed_gate_replaces_the_clean_audit_status_line() {
    let project = broken_project(r#"{"rules":{"unused-file":"off"}}"#);
    let root = project.path();
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-q", "-b", "change"]);
    std::fs::write(root.join("src/extra.ts"), "export const extra = 1;\n").expect("change");
    commit_all(root, "change");
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root_arg(&project),
        "--no-cache",
        "--base",
        "main",
        "--fail-on-parse-error",
    ]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert!(
        !output.stderr.contains("No findings in"),
        "stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains(
            "0 findings in 1 changed file, parse-error gate failed: 1 file did not parse"
        ),
        "stderr: {}",
        output.stderr
    );
}

#[test]
fn a_failed_gate_replaces_the_clean_grouped_status_line() {
    let project = broken_project(r#"{"rules":{"unused-file":"off"}}"#);
    let output = run_fallow_raw(&[
        "dead-code",
        "--root",
        root_arg(&project),
        "--no-cache",
        "--group-by",
        "directory",
        "--fail-on-parse-error",
    ]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert!(
        !output.stderr.contains("No findings found"),
        "stderr: {}",
        output.stderr
    );
    assert!(
        output
            .stderr
            .contains("0 findings, parse-error gate failed: 1 file did not parse"),
        "stderr: {}",
        output.stderr
    );
}

/// A project whose only problem file nests brackets past the parser cap. The
/// file is valid code, so the run must not call it a syntax error, but the
/// gate still counts it: the analysis did not see its imports.
fn too_deep_project() -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"deep-gate-fx","version":"1.0.0","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { deep } from './deep';\nconsole.log(deep);\n",
    )
    .expect("entry");
    let depth = 1_100;
    std::fs::write(
        root.join("src/deep.ts"),
        format!(
            "export const deep = {}1{};\n",
            "(".repeat(depth),
            ")".repeat(depth)
        ),
    )
    .expect("deep file");
    std::fs::write(root.join(".fallowrc.json"), WARN_UNUSED_FILES).expect("config");
    dir
}

#[test]
fn a_too_deep_file_counts_for_the_gate_with_its_reason() {
    let project = too_deep_project();
    let (output, json) = run_json(&project, "dead-code", &["--fail-on-parse-error"]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    let kinds: Vec<&str> = json["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics")
        .iter()
        .filter_map(|diagnostic| diagnostic["kind"].as_str())
        .collect();
    assert!(
        kinds.contains(&"source-nesting-too-deep"),
        "kinds: {kinds:?}"
    );
    assert!(
        !kinds.contains(&"source-parse-degraded"),
        "kinds: {kinds:?}"
    );
    assert_eq!(
        json["gate_outcomes"]["parse-error"]["files"],
        serde_json::json!([{
            "path": "src/deep.ts",
            "error_count": 1,
            "panicked": true,
            "reason": "nesting-too-deep"
        }]),
    );
}

#[test]
fn the_human_run_says_a_too_deep_file_nests_too_deep() {
    let project = too_deep_project();
    let output = run_fallow_raw(&[
        "dead-code",
        "--root",
        root_arg(&project),
        "--no-cache",
        "--fail-on-parse-error",
    ]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert!(
        output
            .stderr
            .contains("  src/deep.ts: nests too deep to parse"),
        "stderr: {}",
        output.stderr
    );
}

fn flow_project() -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "flow-repro",
  "version": "1.0.0",
  "private": true,
  "main": "src/index.js",
  "dependencies": { "cors": "^2.8.5" },
  "devDependencies": { "@babel/plugin-transform-flow-strip-types": "^7.0.0" }
}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/index.js"),
        "// @flow\nimport type { Opts } from './types';\nimport cors from 'cors';\nimport { load } from './load';\nexport function start(o: Opts): void { load(o); cors(); }\n",
    )
    .expect("index.js");
    std::fs::write(
        root.join("src/load.js"),
        "// @flow\nimport { helper } from './helper';\nexport function load(o: { a?: number }): void { helper(o); }\n",
    )
    .expect("load.js");
    std::fs::write(
        root.join("src/helper.js"),
        "export function helper(o) { return o; }\n",
    )
    .expect("helper.js");
    std::fs::write(
        root.join("src/types.js"),
        "// @flow\nexport type Opts = {| a?: number |};\n",
    )
    .expect("types.js");
    dir
}

#[test]
fn flow_parse_degraded_downgrades_caveated_findings_to_warn_and_summarizes_stderr() {
    let project = flow_project();
    let (output, json) = run_json(&project, "dead-code", &[]);
    assert_eq!(
        output.code, 0,
        "caveated findings from Flow parse errors must not fail error-severity-findings gate; stderr: {}",
        output.stderr
    );
    assert_eq!(
        json["gate_outcomes"]["error-severity-findings"]["status"], "pass",
        "gate_outcomes: {}",
        json["gate_outcomes"]
    );
    let findings = json["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("expected findings array in: {json}"));
    assert!(!findings.is_empty(), "expected findings in: {json}");
    for finding in findings {
        assert_eq!(
            finding["severity"], "warn",
            "caveated finding must have warn severity: {finding}"
        );
        assert_eq!(
            finding["details"]["effective_severity"], "warn",
            "caveated finding must have warn effective_severity: {finding}"
        );
    }
    let parse_diags: Vec<&Value> = json["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics")
        .iter()
        .filter(|d| d["kind"] == "source-parse-degraded")
        .collect();
    assert_eq!(parse_diags.len(), 3, "parse_diags: {parse_diags:?}");
    assert!(
        parse_diags.iter().all(|d| d["flow_syntax"] == true),
        "Flow files must set flow_syntax: {parse_diags:?}"
    );
    assert!(
        parse_diags.iter().all(|d| {
            d["message"]
                .as_str()
                .is_some_and(|m| m.contains("Flow") && !m.contains("ignorePatterns"))
        }),
        "Flow diagnostics must mention Flow without suggesting ignorePatterns: {parse_diags:?}"
    );

    let (strict_output, strict_json) = run_json(&project, "dead-code", &["--fail-on-findings"]);
    assert_eq!(
        strict_output.code, 1,
        "--fail-on-findings must still fail on Flow-caveated findings; stderr: {}",
        strict_output.stderr
    );
    let strict_findings = strict_json["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("expected findings array in: {strict_json}"));
    assert!(!strict_findings.is_empty());
    assert!(
        strict_findings
            .iter()
            .all(|f| f["details"]["effective_severity"] == "error"),
        "--fail-on-findings must promote Flow-capped warnings to error: {strict_findings:?}"
    );

    let mut cmd = std::process::Command::new(crate::common::fallow_bin());
    cmd.env_remove("RUST_LOG")
        .env_remove("FALLOW_QUIET")
        .env_remove("CI")
        .args(["dead-code", "--root", root_arg(&project), "--no-cache"]);
    let human = CommandOutput::from_process(cmd.output().expect("run fallow"));
    assert_eq!(human.code, 0, "stderr: {}", human.stderr);
    let parse_warning_lines: Vec<&str> = human
        .stderr
        .lines()
        .filter(|line| line.contains("Flow"))
        .collect();
    assert_eq!(
        parse_warning_lines.len(),
        1,
        "multiple Flow parse degradations must collapse into one stderr summary line; stderr:\n{}",
        human.stderr
    );
    assert!(
        parse_warning_lines[0].contains('3'),
        "summary line must report the count: {}",
        parse_warning_lines[0]
    );
}

#[test]
fn non_flow_syntax_error_keeps_dead_code_errors_and_audit_fails() {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "ts-syntax-repro", "version": "1.0.0", "private": true, "main": "src/index.ts" }"#,
    )
    .expect("package.json");
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").expect("index.ts");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"error"}}"#,
    )
    .expect("config");

    git(root, &["init", "-q"]);
    commit_all(root, "base");

    std::fs::write(
        root.join("src/index.ts"),
        "export const ok = 1;\nconst y = ; foo(;\n",
    )
    .expect("broken index.ts");
    std::fs::write(root.join("src/dead.ts"), "export const dead = 2;\n").expect("dead.ts");
    commit_all(root, "add broken ts and dead file");

    let (output, json) = run_json(&dir, "dead-code", &[]);
    assert_eq!(
        output.code, 1,
        "non-Flow syntax error must not downgrade dead-code errors; stderr: {}",
        output.stderr
    );
    let dead_finding = json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|f| f["rule"] == "unused-file")
        .unwrap_or_else(|| panic!("expected unused-file finding in: {json}"));
    assert_eq!(
        dead_finding["details"]["effective_severity"], "error",
        "non-Flow caveated finding must remain error: {dead_finding}"
    );

    let (audit_output, _) = run_json(&dir, "audit", &["--base", "HEAD~1"]);
    assert_eq!(
        audit_output.code, 1,
        "audit --base on a commit adding a non-Flow syntax error + dead file must exit 1; stderr: {}",
        audit_output.stderr
    );
}
